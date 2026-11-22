<script setup lang="ts">
import { computed, onUnmounted, shallowRef, toRef, watch } from 'vue'
import { updateTtsCharacter, type TtsCharacterPatch } from '../../api/tts'
import { useMultiSpeakerTts } from '../../composables/useMultiSpeakerTts'
import type { ThemePreset } from '../../utils/readerTheme'
import MultiSpeakerPlayer from './MultiSpeakerPlayer.vue'
import TtsCharacterList from './TtsCharacterList.vue'
import TtsPanelShell from './TtsPanelShell.vue'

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
  prevChapter: []
  nextChapter: []
  advance: []
  rateChange: [rate: number]
  playbackChange: [playing: boolean, paused: boolean]
}>()

const activated = shallowRef(props.show)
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
const chapterAction = computed(() => (tts.chapter.value ? '重新生成本章音频' : '生成本章音频'))
const audioSummary = computed(() => {
  const value = tts.chapter.value
  return value ? `${value.spans} 个声音片段 · ${value.audioCacheHits} 次音频缓存命中` : ''
})
const prefetchLine = computed(() => {
  if (tts.prefetchIndex.value != null) {
    return `正在预生成第 ${tts.prefetchIndex.value + 1} 章音频…`
  }
  if (tts.upcomingReadyIndex.value != null && tts.continuous.value) {
    return '下一章音频已就绪'
  }
  return ''
})

function onContinuousToggle(event: Event) {
  tts.setContinuous((event.target as HTMLInputElement).checked)
}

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

defineExpose({
  togglePlayback: tts.togglePlayback,
  stopPlayback: tts.stopPlayback,
})

const savingCharacter = shallowRef(false)

/** 手动维护角色表：保存后 castVersion 推进，既有章节音频据此显示过期 */
async function onCharacterUpdate(characterId: string, patch: TtsCharacterPatch) {
  const bookId = props.bookId
  if (!bookId || savingCharacter.value) return
  savingCharacter.value = true
  tts.clearMessages()
  try {
    tts.cast.value = await updateTtsCharacter(bookId, characterId, patch)
    tts.notice.value = '角色已更新；音色变化后需重新生成对应章节音频'
  } catch (cause) {
    tts.error.value =
      cause instanceof Error && cause.message.trim()
        ? cause.message
        : '角色更新失败，请稍后重试'
  } finally {
    savingCharacter.value = false
  }
}
</script>

<template>
  <TtsPanelShell
    :show="show"
    :theme="theme"
    :chapter-title="chapterTitle"
    engine-info="服务端生成 · 整章多发音人音频"
    @close="emit('close')"
  >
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

    <template v-if="!tts.chapterLoading.value">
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
        <span class="empty-guide">在下方「朗读设置」里先生成角色表，再生成本章音频。</span>
      </div>
    </template>
    <div v-else class="empty-state">正在读取章节音频…</div>

    <div class="chapter-nav">
      <button :disabled="!hasPrev || tts.taskRunning.value" @click="emit('prevChapter')">
        上一章
      </button>
      <span>第 {{ chapterIndex + 1 }} 章</span>
      <button :disabled="!hasNext || tts.taskRunning.value" @click="emit('nextChapter')">
        下一章
      </button>
    </div>

    <div v-if="tts.chapter.value" class="audio-meta">
      <span>{{ audioSummary }}</span>
      <span v-if="chapterVersion">角色表版本 {{ chapterVersion }}</span>
    </div>
    <div v-if="chapterOutdated" class="outdated-note">
      角色表已有新版本；当前音频仍使用旧版本，重新生成后才会更新。
    </div>
    <p v-if="prefetchLine" class="prefetch-line" role="status">{{ prefetchLine }}</p>

    <template #settings>
      <label class="continuous-toggle">
        <input type="checkbox" :checked="tts.continuous.value" @change="onContinuousToggle" />
        <span class="toggle-main">
          <strong>连续播放</strong>
          <small>播完自动切下一章，并预生成后两章音频</small>
        </span>
      </label>

      <div class="regenerate-row">
        <button
          class="primary-action"
          :disabled="tts.taskRunning.value || !tts.cast.value"
          @click="tts.startChapter(!!tts.chapter.value)"
        >
          {{ chapterAction }}
        </button>
      </div>

      <div class="cast-section">
        <div class="cast-summary">
          <div>
            <strong>{{
              tts.cast.value
                ? `${tts.cast.value.characterCount} 个角色`
                : '尚未生成角色表'
            }}</strong>
            <span v-if="castVersion">版本 {{ castVersion }}</span>
            <span v-else>先提取整本书的主要角色，再逐章生成音频。</span>
          </div>
          <button
            class="secondary-action"
            :disabled="tts.taskRunning.value"
            @click="createCast"
          >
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
        <TtsCharacterList
          v-else-if="tts.cast.value"
          :characters="tts.cast.value.characters"
          :saving="savingCharacter"
          @update="onCharacterUpdate"
        />
      </div>
    </template>
  </TtsPanelShell>
</template>

<style scoped>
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

.empty-guide {
  opacity: 0.75;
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

.prefetch-line {
  margin: -4px 0 0;
  font-size: var(--text-xs);
  opacity: 0.6;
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

.regenerate-row {
  display: flex;
}

.primary-action {
  flex: 1;
  min-height: 43px;
  border: 0;
  border-radius: 12px;
  background: var(--color-primary);
  color: var(--color-text-inverse);
  cursor: pointer;
}

.primary-action:disabled {
  opacity: 0.45;
  cursor: default;
}

.cast-section {
  display: flex;
  flex-direction: column;
  gap: 12px;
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
  border: 0;
  border-radius: 12px;
  background: color-mix(in srgb, currentColor 8%, transparent);
  color: inherit;
  cursor: pointer;
}

.secondary-action:disabled {
  opacity: 0.45;
  cursor: default;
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
  .option-grid {
    grid-template-columns: 1fr;
  }
}
</style>
