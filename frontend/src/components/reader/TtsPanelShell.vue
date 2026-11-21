<script setup lang="ts">
import type { ThemePreset } from '../../utils/readerTheme'

/**
 * 听书面板的统一壳：三个引擎（系统语音/OpenAI/多发音人）共用同一布局——
 * 常用播控在主体，引擎特有配置统一收进底部「朗读设置」折叠区。引擎切换
 * 只在阅读器设置的「朗读引擎」区提供，面板不再重复。桌面紧凑居中，
 * 移动端（767px 断点）贴底整宽。
 */
defineProps<{
  show: boolean
  theme: ThemePreset | { popup: string; fontColor: string }
  chapterTitle: string
  /** 标题行副文案（引擎说明、模型/音色等一行信息） */
  engineInfo?: string
}>()

const emit = defineEmits<{
  close: []
}>()
</script>

<template>
  <Transition name="slide-up">
    <section
      v-if="show"
      class="tts-panel"
      :style="{ background: theme.popup, color: theme.fontColor }"
      aria-label="听书"
    >
      <header class="tts-head">
        <div class="tts-title">
          <strong>{{ chapterTitle }}</strong>
          <span v-if="engineInfo">{{ engineInfo }}</span>
        </div>
        <button class="icon-button" aria-label="关闭听书面板" @click="emit('close')">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
            <path d="M18 6 6 18M6 6l12 12" />
          </svg>
        </button>
      </header>

      <div class="tts-main">
        <slot />
      </div>

      <details v-if="$slots.settings" class="tts-settings">
        <summary>朗读设置</summary>
        <div class="tts-settings-body">
          <slot name="settings" />
        </div>
      </details>
    </section>
  </Transition>
</template>

<style scoped>
.tts-panel {
  position: fixed;
  bottom: calc(24px + var(--safe-area-bottom));
  left: 50%;
  transform: translateX(-50%);
  z-index: 30;
  box-sizing: border-box;
  width: min(560px, calc(100vw - 24px));
  max-height: min(76vh, 760px);
  overflow-y: auto;
  overscroll-behavior: contain;
  padding: 15px 17px;
  border-radius: 26px;
  box-shadow: 0 12px 40px rgba(0, 0, 0, 0.24);
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.tts-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
}

.tts-title {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.tts-title strong {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.tts-title span {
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

.tts-main {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.tts-settings {
  padding: 10px 12px;
  border-radius: 12px;
  background: color-mix(in srgb, currentColor 4%, transparent);
  font-size: var(--text-sm);
}

.tts-settings summary {
  cursor: pointer;
  opacity: 0.75;
}

.tts-settings[open] summary {
  margin-bottom: 12px;
}

.tts-settings-body {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

@media (max-width: 767px) {
  .tts-panel {
    width: calc(100vw - 16px);
    max-height: 78vh;
    bottom: calc(80px + var(--safe-area-bottom));
    padding: 13px 13px 15px;
    border-radius: 22px;
  }
}
</style>
