<script setup lang="ts">
import { computed } from 'vue'

const props = defineProps<{
  isPlaying: boolean
  isPaused: boolean
  isBuffering: boolean
  currentTime: number
  duration: number
  rate: number
}>()

const emit = defineEmits<{
  toggle: []
  stop: []
  seek: [seconds: number]
  rateChange: [rate: number]
}>()

function formatTime(value: number) {
  if (!Number.isFinite(value) || value < 0) return '00:00'
  const total = Math.floor(value)
  const hours = Math.floor(total / 3600)
  const minutes = Math.floor((total % 3600) / 60)
  const seconds = total % 60
  return hours
    ? `${hours}:${String(minutes).padStart(2, '0')}:${String(seconds).padStart(2, '0')}`
    : `${String(minutes).padStart(2, '0')}:${String(seconds).padStart(2, '0')}`
}

const currentLabel = computed(() => formatTime(props.currentTime))
const durationLabel = computed(() => formatTime(props.duration))
const playLabel = computed(() =>
  props.isBuffering ? '缓冲中' : props.isPlaying ? '暂停' : props.isPaused ? '继续' : '播放'
)
const rateOptions = computed(() =>
  Array.from(new Set([0.5, 0.75, 1, 1.25, 1.5, 2, 3, props.rate])).sort((a, b) => a - b)
)

function onSeek(event: Event) {
  emit('seek', Number((event.target as HTMLInputElement).value))
}

function onRate(event: Event) {
  emit('rateChange', Number((event.target as HTMLSelectElement).value))
}
</script>

<template>
  <div class="multi-player">
    <div class="player-actions">
      <button class="play-button" :disabled="isBuffering" @click="emit('toggle')">
        <svg v-if="isPlaying" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
          <path d="M7 5h4v14H7zm6 0h4v14h-4z" />
        </svg>
        <svg v-else viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
          <path d="m8 5 11 7-11 7z" />
        </svg>
        {{ playLabel }}
      </button>
      <button class="stop-button" @click="emit('stop')">停止</button>
      <label class="rate-control">
        <span>倍速</span>
        <select :value="rate" @change="onRate">
          <option v-for="value in rateOptions" :key="value" :value="value">{{ value }}×</option>
        </select>
      </label>
    </div>
    <div class="timeline">
      <span>{{ currentLabel }}</span>
      <input
        class="timeline-range"
        type="range"
        min="0"
        :max="Math.max(duration, 0)"
        step="0.1"
        :value="currentTime"
        aria-label="音频播放进度"
        @input="onSeek"
      />
      <span>{{ durationLabel }}</span>
    </div>
  </div>
</template>

<style scoped>
.multi-player {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 14px;
  border-radius: 16px;
  background: color-mix(in srgb, currentColor 5%, transparent);
}

.player-actions {
  display: flex;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}

.play-button,
.stop-button {
  min-height: 42px;
  border: 0;
  border-radius: 12px;
  padding: 0 16px;
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 7px;
}

.play-button {
  flex: 1;
  background: var(--color-primary);
  color: var(--color-text-inverse);
}

.play-button:disabled {
  opacity: 0.55;
  cursor: wait;
}

.play-button svg {
  width: 18px;
  height: 18px;
}

.stop-button {
  background: color-mix(in srgb, currentColor 9%, transparent);
  color: inherit;
}

.rate-control {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: var(--text-sm);
}

.rate-control select {
  min-height: 38px;
  border: 1px solid color-mix(in srgb, currentColor 12%, transparent);
  border-radius: 10px;
  background: var(--color-surface, transparent);
  color: inherit;
  padding: 0 8px;
}

.timeline {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  align-items: center;
  gap: 10px;
  font-size: var(--text-xs);
  font-variant-numeric: tabular-nums;
  opacity: 0.85;
}

.timeline-range {
  width: 100%;
  min-width: 0;
  accent-color: var(--color-primary);
}

@media (max-width: 767px) {
  .multi-player {
    padding: 12px;
  }

  .play-button,
  .stop-button {
    min-height: 40px;
    padding: 0 12px;
  }
}
</style>
