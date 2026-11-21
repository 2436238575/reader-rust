<script setup lang="ts">
import { computed, onUnmounted, shallowRef, toRef, watch } from 'vue'
import { useMultiSpeakerTts } from '../../composables/useMultiSpeakerTts'
import type { SpeechProvider } from '../../composables/useReaderTts'
import type { ThemePreset } from '../../utils/readerTheme'
import MultiSpeakerPlayer from './MultiSpeakerPlayer.vue'
import TtsCharacterList from './TtsCharacterList.vue'

const props = defineProps<{
  show: boolean
  theme: ThemePreset | { popup: string; fontColor: string }
  bookId: string
  chapterIndex: number
  chapterTitle: string
  hasPrev: boolean
  hasNext: boolean
  rate: number
}>()

const emit = defineEmits<{
  close: []
  providerChange: [provider: SpeechProvider]
  prevChapter: []
  nextChapter: []
  advance: []
  rateChange: [rate: number]
  playbackChange: [playing: boolean, paused: boolean]
}>()

const activated = shallowRef(props.show)
const tab = shallowRef<'chapter' | 'cast'>('chapter')
const castTop = shallowRef(30)
const castMinTurns = shallowRef(12)
const castRefresh = shallowRef(false)

watch(
  () => props.show,
  (show) => {
    if (show) activated.value = true
  },
  { immediate: true }
)

const enabled = computed(() => activated.value && !!props.bookId)
const tts = useMultiSpeakerTts({
  bookId: toRef(props, 'bookId'),
  chapterIndex: toRef(props, 'chapterIndex'),
  enabled,
  playbackRate: toRef(props, 'rate'),
  hasNext: toRef(props, 'hasNext'),
  onAdvanceChapter: () => emit('advance'),
})

watch(
  [tts.isPlaying, tts.isPaused],
  ([playing, paused]) => {
    emit('playbackChange', playing, paused)
  },
  { immediate: true }
)

onUnmounted(() => emit('playbackChange', false, false))

const taskTitle = computed(() =>
  tts.taskKind.value === 'cast' ? '正在生成角色表' : '正在生成章节音频'
)
const castVersion = computed(() => tts.cast.value?.castVersion?.slice(0, 8) || '')
const chapterVersion = computed(() => tts.chapter.value?.castVersion?.slice(0, 8) || '')
const chapterOutdated = computed(
  () =>
    !!(
      tts.cast.value?.castVersion &&
      tts.chapter.value?.castVersion &&
      tts.cast.value.castVersion !== tts.chapter.value.castVersion
    )
)
const chapterAction = computed(() => (tts.chapter.value ? '重新生成章节' : '生成本章音频'))
const audioSummary = computed(() => {
  const value = tts.chapter.value
  return value ? `${value.spans} 个声音片段 · ${value.audioCacheHits} 次音频缓存命中` : ''
})

watch([tts.castLoading, tts.cast], ([loading, value]) => {
  if (activated.value && !loading && !value && !tts.taskRunning.value) tab.value = 'cast'
})

function createCast() {
  void tts.startCast({
    top: Number.isFinite(castTop.value)
      ? Math.max(1, Math.min(100, Math.round(castTop.value)))
      : 30,
    minTurns: Number.isFinite(castMinTurns.value)
      ? Math.max(1, Math.min(1000, Math.round(castMinTurns.value)))
      : 12,
    refresh: castRefresh.value,
  })
}

function onContinuousToggle(event: Event) {
  tts.setContinuous((event.target as HTMLInputElement).checked)
}

const prefetchLine = computed(() => {
  if (tts.prefetchIndex.value != null) {
    return `正在预生成第 ${tts.prefetchIndex.value + 1} 章音频…`
  }
  if (tts.upcomingReadyIndex.value != null && tts.continuous.value) {
    return '下一章音频已就绪'
  }
  return ''
})

defineExpose({
  togglePlayback: tts.togglePlayback,
  stopPlayback: tts.stopPlayback,
})
</script>

<template>
  <Transition name="slide-up">
    <section
      v-if="show"
      class="multi-tts-panel"
      :style="{ background: theme.popup, color: theme.fontColor }"
      aria-label="多发音人朗读"
    >
      <div class="provider-switch" aria-label="朗读模式">
        <button @click="emit('providerChange', 'system')">系统语音</button>
        <button @click="emit('providerChange', 'openai')">OpenAI Speech</button>
        <button class="active" aria-current="page">多发音人</button>
      </div>

      <header class="panel-head">
        <div class="panel-title">
          <strong>{{ chapterTitle }}</strong>
          <span>服务端生成 · 整章多发音人音频</span>
        </div>
        <button class="icon-button" aria-label="关闭多发音人面板" @click="emit('close')">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
            <path d="M18 6 6 18M6 6l12 12" />
          </svg>
        </button>
      </header>

      <div class="panel-tabs" role="tablist">
        <button :class="{ active: tab === 'chapter' }" role="tab" @click="tab = 'chapter'">
          本章音频
        </button>
        <button :class="{ active: tab === 'cast' }" role="tab" @click="tab = 'cast'">
          角色表<span v-if="tts.cast.value"> · {{ tts.cast.value.characterCount }}</span>
        </button>
      </div>

      <div v-if="tts.activeTask.value && tts.taskRunning.value" class="task-card" role="status">
        <div class="task-heading">
          <strong>{{ taskTitle }}</strong>
          <span v-if="tts.activeTask.value.state === 'cancelling'">正在取消</span>
          <span v-else-if="tts.activeTask.value.progress.total > 0"
            >{{ tts.progressPercent.value }}%</span
          >
        </div>
        <p>{{ tts.activeTask.value.progress.message || '任务已进入后台队列' }}</p>
        <div v-if="tts.activeTask.value.progress.total > 0" class="task-progress">
          <div :style="{ width: `${tts.progressPercent.value}%` }"></div>
        </div>
        <button
          :disabled="tts.activeTask.value.state === 'cancelling'"
          @click="tts.cancelActiveTask"
        >
          取消任务
        </button>
      </div>

      <div v-if="tts.error.value" class="message error" role="alert">
        <span>{{ tts.error.value }}</span>
        <button aria-label="关闭错误" @click="tts.clearMessages">×</button>
      </div>
      <div v-else-if="tts.notice.value" class="message notice" role="status">
        <span>{{ tts.notice.value }}</span>
        <button aria-label="关闭提示" @click="tts.clearMessages">×</button>
      </div>

      <div v-if="tab === 'chapter'" class="tab-content">
        <div class="chapter-nav">
          <button :disabled="!hasPrev || tts.taskRunning.value" @click="emit('prevChapter')">
            上一章
          </button>
          <span>第 {{ chapterIndex + 1 }} 章</span>
          <button :disabled="!hasNext || tts.taskRunning.value" @click="emit('nextChapter')">
            下一章
          </button>
        </div>

        <label class="continuous-toggle">
          <input type="checkbox" :checked="tts.continuous.value" @change="onContinuousToggle" />
          <span class="toggle-main">
            <strong>连续播放</strong>
            <small>播完自动切下一章，并预生成后两章音频</small>
          </span>
        </label>
        <p v-if="prefetchLine" class="prefetch-line" role="status">{{ prefetchLine }}</p>

        <div v-if="tts.chapterLoading.value" class="empty-state">正在读取章节音频…</div>
        <template v-else>
          <MultiSpeakerPlayer
            v-if="tts.chapter.value && tts.audioUrl.value"
            :is-playing="tts.isPlaying.value"
            :is-paused="tts.isPaused.value"
            :is-buffering="tts.isBuffering.value"
            :current-time="tts.currentTime.value"
            :duration="tts.duration.value"
            :rate="rate"
            @toggle="tts.togglePlayback"
            @stop="tts.stopPlayback"
            @seek="tts.seek"
            @rate-change="emit('rateChange', $event)"
          />
          <div v-else class="empty-state">
            <strong>本章还没有多发音人音频</strong>
            <span>生成后即可播放已保存的 WAV，无需重复合成。</span>
          </div>

          <div v-if="tts.chapter.value" class="audio-meta">
            <span>{{ audioSummary }}</span>
            <span v-if="chapterVersion">角色表版本 {{ chapterVersion }}</span>
          </div>
          <div v-if="chapterOutdated" class="outdated-note">
            角色表已有新版本；当前音频仍使用旧版本，重新生成后才会更新。
          </div>

          <button
            v-if="tts.cast.value"
            class="primary-action"
            :disabled="tts.taskRunning.value"
            @click="tts.startChapter(!!tts.chapter.value)"
          >
            {{ chapterAction }}
          </button>
          <button
            v-else
            class="primary-action"
            :disabled="tts.taskRunning.value"
            @click="tab = 'cast'"
          >
            先生成角色表
          </button>
        </template>
      </div>

      <div v-else class="tab-content">
        <div class="cast-summary">
          <div>
            <strong>{{
              tts.cast.value ? `${tts.cast.value.characterCount} 个角色` : '尚未生成角色表'
            }}</strong>
            <span v-if="castVersion">版本 {{ castVersion }}</span>
            <span v-else>先提取整本书的主要角色，再逐章生成音频。</span>
          </div>
          <button class="secondary-action" :disabled="tts.taskRunning.value" @click="createCast">
            {{ tts.cast.value ? '重新生成' : '生成角色表' }}
          </button>
        </div>

        <details class="cast-options">
          <summary>生成参数</summary>
          <div class="option-grid">
            <label>
              <span>主要角色上限</span>
              <input v-model.number="castTop" type="number" min="1" max="100" />
            </label>
            <label>
              <span>最少台词段数</span>
              <input v-model.number="castMinTurns" type="number" min="1" max="1000" />
            </label>
          </div>
          <label class="refresh-option">
            <input v-model="castRefresh" type="checkbox" />
            强制刷新文字模型缓存
          </label>
        </details>

        <div v-if="tts.castLoading.value" class="empty-state">正在读取角色表…</div>
        <TtsCharacterList v-else-if="tts.cast.value" :characters="tts.cast.value.characters" />
        <div v-else class="empty-state">生成后可在这里检查每个角色的基准音色和正文证据。</div>
      </div>
    </section>
  </Transition>
</template>

<style scoped>
.multi-tts-panel {
  position: fixed;
  bottom: calc(24px + var(--safe-area-bottom));
  left: 50%;
  transform: translateX(-50%);
  z-index: 30;
  box-sizing: border-box;
  width: min(720px, calc(100vw - 24px));
  max-height: min(76vh, 760px);
  overflow-y: auto;
  overscroll-behavior: contain;
  padding: 16px 18px;
  border-radius: 26px;
  box-shadow: 0 12px 40px rgba(0, 0, 0, 0.24);
  display: flex;
  flex-direction: column;
  gap: 13px;
}

.provider-switch,
.panel-tabs {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 6px;
  padding: 4px;
  border-radius: 12px;
  background: color-mix(in srgb, currentColor 5%, transparent);
}

.provider-switch button,
.panel-tabs button {
  min-height: 36px;
  border: 0;
  border-radius: 9px;
  background: transparent;
  color: inherit;
  cursor: pointer;
  font-size: var(--text-sm);
}

.provider-switch button.active,
.panel-tabs button.active {
  background: var(--color-primary);
  color: var(--color-text-inverse);
}

.panel-tabs {
  grid-template-columns: repeat(2, minmax(0, 1fr));
}

.panel-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
}

.panel-title {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.panel-title strong {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.panel-title span {
  font-size: var(--text-xs);
  opacity: 0.6;
}

.icon-button {
  width: 38px;
  height: 38px;
  flex-shrink: 0;
  border: 0;
  border-radius: 11px;
  background: color-mix(in srgb, currentColor 6%, transparent);
  color: inherit;
  cursor: pointer;
}

.icon-button svg {
  width: 19px;
  height: 19px;
}

.task-card {
  padding: 13px;
  border-radius: 14px;
  background: color-mix(in srgb, var(--color-primary) 9%, transparent);
}

.task-heading {
  display: flex;
  justify-content: space-between;
  gap: 12px;
}

.task-card p {
  margin: 6px 0 10px;
  font-size: var(--text-sm);
  opacity: 0.75;
}

.task-progress {
  height: 5px;
  overflow: hidden;
  border-radius: 99px;
  background: color-mix(in srgb, currentColor 10%, transparent);
}

.task-progress div {
  height: 100%;
  border-radius: inherit;
  background: var(--color-primary);
  transition: width 0.25s ease;
}

.task-card button {
  margin-top: 10px;
  border: 0;
  background: transparent;
  color: var(--color-primary);
  padding: 0;
  cursor: pointer;
}

.message {
  display: flex;
  justify-content: space-between;
  gap: 10px;
  padding: 10px 12px;
  border-radius: 11px;
  font-size: var(--text-sm);
}

.message.error {
  background: color-mix(in srgb, var(--color-danger, #d84c4c) 12%, transparent);
}

.message.notice {
  background: color-mix(in srgb, var(--color-primary) 8%, transparent);
}

.message button {
  border: 0;
  background: transparent;
  color: inherit;
  cursor: pointer;
}

.tab-content {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.chapter-nav {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  font-size: var(--text-xs);
  opacity: 0.75;
}

.chapter-nav button {
  border: 0;
  background: transparent;
  color: var(--color-primary);
  cursor: pointer;
  padding: 6px;
}

.chapter-nav button:disabled {
  opacity: 0.35;
  cursor: default;
}

.continuous-toggle {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 9px 11px;
  border-radius: 10px;
  background: color-mix(in srgb, currentColor 5%, transparent);
  cursor: pointer;
}

.continuous-toggle input {
  flex-shrink: 0;
  accent-color: var(--color-primary);
  width: 16px;
  height: 16px;
}

.toggle-main {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.toggle-main small {
  font-size: var(--text-xs);
  opacity: 0.6;
}

.prefetch-line {
  margin: -4px 0 0;
  font-size: var(--text-xs);
  opacity: 0.6;
}

.empty-state {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 6px;
  padding: 22px 12px;
  text-align: center;
  font-size: var(--text-sm);
  opacity: 0.65;
}

.audio-meta {
  display: flex;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 6px 12px;
  font-size: var(--text-xs);
  opacity: 0.6;
}

.outdated-note {
  padding: 9px 11px;
  border-radius: 10px;
  background: color-mix(in srgb, currentColor 6%, transparent);
  font-size: var(--text-xs);
  line-height: 1.5;
}

.primary-action,
.secondary-action {
  border: 0;
  border-radius: 12px;
  cursor: pointer;
}

.primary-action {
  min-height: 43px;
  background: var(--color-primary);
  color: var(--color-text-inverse);
}

.primary-action:disabled,
.secondary-action:disabled {
  opacity: 0.45;
  cursor: default;
}

.cast-summary {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 12px;
}

.cast-summary > div {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.cast-summary span {
  font-size: var(--text-xs);
  opacity: 0.6;
}

.secondary-action {
  flex-shrink: 0;
  padding: 9px 13px;
  background: color-mix(in srgb, currentColor 8%, transparent);
  color: inherit;
}

.cast-options {
  padding: 10px 12px;
  border-radius: 12px;
  background: color-mix(in srgb, currentColor 4%, transparent);
  font-size: var(--text-sm);
}

.cast-options summary {
  cursor: pointer;
}

.option-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
  margin-top: 12px;
}

.option-grid label {
  display: flex;
  flex-direction: column;
  gap: 5px;
}

.option-grid input {
  width: 100%;
  box-sizing: border-box;
  min-height: 38px;
  border: 1px solid color-mix(in srgb, currentColor 12%, transparent);
  border-radius: 9px;
  background: var(--color-surface, transparent);
  color: inherit;
  padding: 0 9px;
}

.refresh-option {
  display: flex;
  align-items: center;
  gap: 7px;
  margin-top: 10px;
}

@media (max-width: 767px) {
  .multi-tts-panel {
    width: calc(100vw - 16px);
    max-height: 78vh;
    bottom: calc(80px + var(--safe-area-bottom));
    padding: 13px 13px 15px;
    border-radius: 22px;
  }

  .provider-switch button,
  .panel-tabs button {
    font-size: var(--text-xs);
  }

  .option-grid {
    grid-template-columns: 1fr;
  }
}
</style>
