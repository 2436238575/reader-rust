<script setup lang="ts">
import { computed, shallowRef, watch } from 'vue'
import type { TtsCharacter } from '../../api/tts'

const props = defineProps<{ characters: TtsCharacter[] }>()
const selectedId = shallowRef<string | null>(null)
const selected = computed(
  () => props.characters.find((item) => item.id === selectedId.value) ?? null
)

watch(
  () => props.characters,
  (characters) => {
    if (selectedId.value && !characters.some((item) => item.id === selectedId.value)) {
      selectedId.value = null
    }
  }
)

function confidenceLabel(value: string) {
  return (
    ({ high: '证据充分', medium: '证据一般', low: '证据较少' } as Record<string, string>)[value] ||
    '未评级'
  )
}
</script>

<template>
  <div class="character-list">
    <div v-if="!characters.length" class="character-empty">角色表暂无角色</div>
    <template v-else>
      <button
        v-for="character in characters"
        :key="character.id"
        class="character-card"
        :class="{ selected: selectedId === character.id }"
        @click="selectedId = selectedId === character.id ? null : character.id"
      >
        <span class="character-main">
          <strong>{{ character.name }}</strong>
          <span>{{ character.gender }} · {{ character.age }} · {{ character.turns }} 段台词</span>
        </span>
        <span class="character-expand">{{ selectedId === character.id ? '收起' : '详情' }}</span>
      </button>
    </template>

    <section v-if="selected" class="character-detail" aria-live="polite">
      <div class="detail-heading">
        <strong>{{ selected.name }}</strong>
        <span>{{ confidenceLabel(selected.evidenceConfidence) }}</span>
      </div>
      <p v-if="selected.aliases?.length" class="detail-line">
        别名：{{ selected.aliases.join('、') }}
      </p>
      <p v-if="selected.personality" class="detail-line">性格：{{ selected.personality }}</p>
      <div class="detail-block">
        <span>基准音色</span>
        <p>{{ selected.voiceDescription }}</p>
      </div>
      <div v-if="selected.performanceHints?.length" class="detail-block">
        <span>稳定表演提示</span>
        <ul>
          <li v-for="hint in selected.performanceHints || []" :key="hint">{{ hint }}</li>
        </ul>
      </div>
      <div v-if="selected.sources?.length" class="detail-block">
        <span>正文证据</span>
        <blockquote
          v-for="source in selected.sources || []"
          :key="`${source.index}-${source.quote}`"
        >
          第 {{ source.index }} 章：{{ source.quote }}
        </blockquote>
      </div>
    </section>
  </div>
</template>

<style scoped>
.character-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.character-empty {
  padding: 24px 0;
  text-align: center;
  opacity: 0.6;
}

.character-card {
  width: 100%;
  border: 1px solid color-mix(in srgb, currentColor 8%, transparent);
  border-radius: 13px;
  background: color-mix(in srgb, currentColor 4%, transparent);
  color: inherit;
  padding: 12px;
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 12px;
  text-align: left;
  cursor: pointer;
}

.character-card.selected {
  border-color: var(--color-primary);
}

.character-main {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.character-main strong {
  font-size: var(--text-base);
}

.character-main span,
.character-expand {
  font-size: var(--text-xs);
  opacity: 0.65;
}

.character-expand {
  flex-shrink: 0;
  color: var(--color-primary);
  opacity: 1;
}

.character-detail {
  padding: 14px;
  border-radius: 14px;
  background: color-mix(in srgb, currentColor 5%, transparent);
  font-size: var(--text-sm);
  line-height: 1.65;
}

.detail-heading {
  display: flex;
  justify-content: space-between;
  gap: 12px;
  margin-bottom: 8px;
}

.detail-heading span {
  font-size: var(--text-xs);
  opacity: 0.6;
}

.detail-line {
  margin: 4px 0;
}

.detail-block {
  margin-top: 12px;
}

.detail-block > span {
  font-size: var(--text-xs);
  opacity: 0.6;
}

.detail-block p,
.detail-block ul {
  margin: 5px 0 0;
}

.detail-block ul {
  padding-left: 20px;
}

.detail-block blockquote {
  margin: 7px 0 0;
  padding-left: 10px;
  border-left: 2px solid var(--color-primary);
  opacity: 0.75;
}
</style>
