<script setup lang="ts">
import TtsPanelShell from './TtsPanelShell.vue'
import type { ThemePreset } from '../../utils/readerTheme'

defineProps<{
  show: boolean
  theme: ThemePreset | { popup: string; fontColor: string }
  chapterTitle?: string
  provider: 'system' | 'openai'
  providerLabel: string
  isSpeaking: boolean
  isLoading: boolean
  isPaused: boolean
  voices: SpeechSynthesisVoice[]
  voiceName: string
  rate: number
  pitch: number
  supportsPitch: boolean
  openaiModel: string
  openaiVoice: string
  openaiSource: 'browser' | 'server'
  stopAfterMinutes: number
  timerText: string
}>()

defineEmits<{
  close: []
  prev: []
  'toggle-play': []
  stop: []
  next: []
  'voice-change': [value: string]
  'openai-voice-change': [value: string]
  'rate-change': [delta: number]
  'pitch-change': [delta: number]
  'timer-change': [minutes: number]
}>()

const timers = [0, 15, 30, 60]
</script>

<template>
  <TtsPanelShell
    :show="show"
    :theme="theme"
    :chapter-title="chapterTitle || '当前章节'"
    :engine-info="
      provider === 'openai'
        ? providerLabel +
          ' · ' +
          (openaiSource === 'server' ? '后端转发' : `${openaiModel} / ${openaiVoice}`)
        : providerLabel
    "
    @close="$emit('close')"
  >
    <div class="tts-btns">
      <button @click="$emit('prev')">上一段</button>
      <!-- 暂停态优先于 isSpeaking 判断：OpenAI 路径暂停时 isSpeaking=false，
           先判 isSpeaking 会把「继续」错显成「开始」并走成重读 -->
      <button class="primary" :disabled="isLoading" @click="$emit('toggle-play')">
        {{ isLoading ? '加载中' : isPaused ? '继续' : isSpeaking ? '暂停' : '开始' }}
      </button>
      <button @click="$emit('stop')">停止</button>
      <button @click="$emit('next')">下一段</button>
    </div>

    <div class="tts-timer-row">
      <span class="tts-label">定时停止</span>
      <div class="tts-timer-actions">
        <button
          v-for="minutes in timers"
          :key="minutes"
          :class="{ active: stopAfterMinutes === minutes }"
          @click="$emit('timer-change', minutes)"
        >
          {{ minutes === 0 ? '关闭' : `${minutes}分钟` }}
        </button>
      </div>
      <div v-if="timerText" class="tts-timer-text">{{ timerText }}</div>
    </div>

    <template #settings>
      <select
        v-if="provider === 'system'"
        class="tts-voice-select"
        :value="voiceName"
        aria-label="朗读音源"
        @change="$emit('voice-change', ($event.target as HTMLSelectElement).value)"
      >
        <option value="">系统默认</option>
        <option v-for="voice in voices" :key="voice.name" :value="voice.name">
          {{ voice.name }} ({{ voice.lang }})
        </option>
      </select>
      <div v-else-if="openaiSource === 'server'" class="tts-source-note">
        OpenAI Speech 由后端转发，音色与语速在服务端配置
      </div>
      <input
        v-else
        class="tts-voice-select"
        type="text"
        :value="openaiVoice"
        placeholder="语音音色，如 alloy"
        aria-label="语音音色"
        @input="$emit('openai-voice-change', ($event.target as HTMLInputElement).value)"
      />

      <div class="tts-tuning">
        <div class="tts-stepper">
          <span class="tts-label">语速</span>
          <button @click="$emit('rate-change', -0.1)">-</button>
          <span>{{ rate.toFixed(1) }}</span>
          <button @click="$emit('rate-change', 0.1)">+</button>
        </div>
        <div v-if="supportsPitch" class="tts-stepper">
          <span class="tts-label">语调</span>
          <button @click="$emit('pitch-change', -0.1)">-</button>
          <span>{{ pitch.toFixed(1) }}</span>
          <button @click="$emit('pitch-change', 0.1)">+</button>
        </div>
      </div>
    </template>
  </TtsPanelShell>
</template>

<style scoped>
.tts-btns {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 8px;
}

.tts-btns button {
  min-height: 42px;
  border: 0;
  border-radius: 12px;
  padding: 0 10px;
  background: color-mix(in srgb, currentColor 9%, transparent);
  color: inherit;
  cursor: pointer;
  font-size: var(--text-base);
  white-space: nowrap;
}

.tts-btns button.primary {
  background: var(--color-primary);
  color: var(--color-text-inverse);
}

.tts-btns button:disabled {
  opacity: 0.55;
  cursor: wait;
}

.tts-timer-row {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.tts-timer-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}

.tts-timer-actions button {
  border: 0;
  border-radius: 999px;
  padding: 8px 12px;
  background: color-mix(in srgb, currentColor 6%, transparent);
  color: inherit;
  font-size: var(--text-sm);
  cursor: pointer;
}

.tts-timer-actions button.active {
  background: var(--color-primary);
  color: var(--color-text-inverse);
}

.tts-timer-text {
  font-size: var(--text-xs);
  opacity: 0.65;
}

.tts-label {
  font-size: var(--text-sm);
  opacity: 0.7;
}

.tts-voice-select {
  width: 100%;
  box-sizing: border-box;
  min-height: 40px;
  padding: 0 12px;
  border: 1px solid color-mix(in srgb, currentColor 12%, transparent);
  border-radius: 11px;
  background: var(--color-surface, transparent);
  color: inherit;
}

.tts-source-note {
  padding: 10px 12px;
  border-radius: 11px;
  background: color-mix(in srgb, currentColor 5%, transparent);
  font-size: var(--text-sm);
  opacity: 0.75;
}

.tts-tuning {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
}

.tts-tuning > :only-child {
  grid-column: 1 / -1;
}

.tts-stepper {
  min-width: 0;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 8px 12px;
  border-radius: 11px;
  background: color-mix(in srgb, currentColor 5%, transparent);
  font-variant-numeric: tabular-nums;
}

.tts-stepper button {
  width: 36px;
  height: 36px;
  border: 0;
  border-radius: 10px;
  background: var(--color-primary);
  color: var(--color-text-inverse);
  cursor: pointer;
  font-size: var(--text-lg);
}

@media (max-width: 767px) {
  .tts-btns button {
    min-height: 40px;
    font-size: var(--text-sm);
  }

  .tts-stepper {
    padding: 6px 10px;
    gap: 6px;
    font-size: var(--text-sm);
  }

  .tts-stepper button {
    width: 32px;
    height: 32px;
    border-radius: 9px;
  }
}
</style>
