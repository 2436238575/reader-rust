<script setup lang="ts">
import { computed, reactive, shallowRef, watch } from 'vue'
import type { TtsCharacter, TtsCharacterPatch } from '../../api/tts'

/** 与后端 MIMO_PRESET_VOICES 同源；后端 422 文案兜底校验 */
const PRESET_VOICES = ['冰糖', '茉莉', '苏打', '白桦', 'mimo_default'] as const

const props = defineProps<{
  characters: TtsCharacter[]
  saving: boolean
}>()

const emit = defineEmits<{
  update: [characterId: string, patch: TtsCharacterPatch]
}>()

const selectedId = shallowRef<string | null>(null)
const editing = shallowRef(false)
const form = reactive({
  voiceDescription: '',
  gender: '',
  age: '',
  aliasesText: '',
})

const selected = computed(() =>
  props.characters.find((item) => item.id === selectedId.value) || null
)

watch(
  () => props.characters,
  (characters) => {
    if (selectedId.value && !characters.some((item) => item.id === selectedId.value)) {
      selectedId.value = null
      editing.value = false
    }
  }
)

// 保存成功后 characters 刷新：表单跟随最新数据复位
watch(selected, (character) => {
  if (!character) {
    editing.value = false
    return
  }
  form.voiceDescription = character.voiceDescription || ''
  form.gender = character.gender || ''
  form.age = character.age || ''
  form.aliasesText = (character.aliases || []).join('、')
})

function toggleSelected(id: string) {
  selectedId.value = selectedId.value === id ? null : id
  editing.value = false
}

/** 未给出的字段显式置 null：与后端 serde default 等价（null = 不更新） */
function fullPatch(partial: Partial<TtsCharacterPatch>): TtsCharacterPatch {
  return {
    age: null,
    aliases: null,
    gender: null,
    locked: null,
    presetVoice: null,
    voiceDescription: null,
    ...partial,
  }
}

function confidenceLabel(value: string) {
  return (
    ({ high: '证据充分', medium: '证据一般', low: '证据较少' } as Record<string, string>)[value] ||
    '未评级'
  )
}

function presetLabel(character: TtsCharacter) {
  return character.presetVoice ? `预设音色 ${character.presetVoice}` : '按音色描述合成'
}

function setPreset(voice: string) {
  const character = selected.value
  if (!character) return
  emit('update', character.id, fullPatch({ presetVoice: voice }))
}

function setLocked(locked: boolean) {
  const character = selected.value
  if (!character) return
  emit('update', character.id, fullPatch({ locked }))
}

function saveEdits() {
  const character = selected.value
  if (!character) return
  const aliases = form.aliasesText
    .split(/[、,，;；]/)
    .map((item) => item.trim())
    .filter(Boolean)
  // 空描述由后端 422 拦截，前端不重复文案
  emit(
    'update',
    character.id,
    fullPatch({
      voiceDescription: form.voiceDescription.trim(),
      gender: form.gender.trim(),
      age: form.age.trim(),
      aliases,
    })
  )
  editing.value = false
}
</script>

<template>
  <div class="character-list">
    <div v-if="!characters.length" class="character-empty">角色表暂无角色</div>
    <template v-else>
      <template v-for="character in characters" :key="character.id">
        <button
          class="character-card"
          :class="{ selected: selectedId === character.id }"
          @click="toggleSelected(character.id)"
        >
          <span class="character-main">
            <strong>
              {{ character.name }}
              <em v-if="character.locked" class="lock-mark" title="已锁定：重新生成时跳过"
                >锁</em
              >
            </strong>
            <span
              >{{ character.gender }} · {{ character.age }} · {{ character.turns }} 段台词 ·
              {{ presetLabel(character) }}</span
            >
          </span>
          <span class="character-expand">{{ selectedId === character.id ? '收起' : '详情' }}</span>
        </button>
        <!-- 详情就地展开在该条目下方，而不是统一拼在列表末尾 -->
        <section v-if="selectedId === character.id" class="character-detail" aria-live="polite">
          <div class="detail-heading">
            <strong>{{ character.name }}</strong>
            <span>{{ confidenceLabel(character.evidenceConfidence) }}</span>
          </div>
          <p v-if="character.aliases?.length" class="detail-line">
            别名：{{ character.aliases.join('、') }}
          </p>
          <p v-if="character.personality" class="detail-line">性格：{{ character.personality }}</p>
          <div class="detail-block">
            <span>基准音色</span>
            <p>{{ character.voiceDescription }}</p>
          </div>
          <div v-if="character.performanceHints?.length" class="detail-block">
            <span>稳定表演提示</span>
            <ul>
              <li v-for="hint in character.performanceHints || []" :key="hint">{{ hint }}</li>
            </ul>
          </div>
          <div v-if="character.sources?.length" class="detail-block">
            <span>正文证据</span>
            <blockquote
              v-for="source in character.sources || []"
              :key="`${source.index}-${source.quote}`"
            >
              第 {{ source.index }} 章：{{ source.quote }}
            </blockquote>
          </div>

          <!-- 手动维护：预设音色、锁定、编辑 -->
          <div class="manual-controls">
            <label class="control-item">
              <span>合成音色</span>
              <select
                :value="character.presetVoice || ''"
                :disabled="saving"
                @change="setPreset((($event.target as HTMLSelectElement).value))"
              >
                <option value="">按音色描述合成</option>
                <option v-for="voice in PRESET_VOICES" :key="voice" :value="voice">
                  预设 {{ voice }}
                </option>
              </select>
            </label>
            <label class="control-item lock-item">
              <input
                type="checkbox"
                :checked="!!character.locked"
                :disabled="saving"
                @change="setLocked(($event.target as HTMLInputElement).checked)"
              />
              <span>锁定（重新生成与增量更新跳过，仅手动编辑）</span>
            </label>
          </div>
          <div class="edit-area">
            <button class="edit-toggle" @click="editing = !editing">
              {{ editing ? '取消编辑' : '编辑描述与别名' }}
            </button>
            <template v-if="editing">
              <label class="edit-field">
                <span>基准音色描述</span>
                <textarea v-model="form.voiceDescription" rows="3" />
              </label>
              <div class="edit-grid">
                <label class="edit-field">
                  <span>性别</span>
                  <input v-model="form.gender" type="text" />
                </label>
                <label class="edit-field">
                  <span>年龄</span>
                  <input v-model="form.age" type="text" />
                </label>
              </div>
              <label class="edit-field">
                <span>别名（顿号或逗号分隔，整组替换）</span>
                <input v-model="form.aliasesText" type="text" placeholder="例如：小雪、雪酱" />
              </label>
              <button class="edit-save" :disabled="saving" @click="saveEdits">
                {{ saving ? '保存中…' : '保存修改' }}
              </button>
            </template>
          </div>
        </section>
      </template>
    </template>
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

.lock-mark {
  font-size: var(--text-xs);
  font-style: normal;
  color: var(--color-primary);
  margin-left: 5px;
  border: 1px solid color-mix(in srgb, var(--color-primary) 55%, transparent);
  border-radius: 5px;
  padding: 0 4px;
  vertical-align: 1px;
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

.manual-controls {
  margin-top: 14px;
  display: flex;
  flex-wrap: wrap;
  gap: 12px;
}

.control-item {
  display: flex;
  align-items: center;
  gap: 7px;
  font-size: var(--text-xs);
}

.control-item span {
  opacity: 0.7;
}

.control-item select {
  min-height: 34px;
  border: 1px solid color-mix(in srgb, currentColor 14%, transparent);
  border-radius: 9px;
  background: var(--color-surface, transparent);
  color: inherit;
  padding: 0 7px;
}

.lock-item input {
  width: 15px;
  height: 15px;
  accent-color: var(--color-primary);
}

.edit-area {
  margin-top: 10px;
  display: flex;
  flex-direction: column;
  gap: 9px;
}

.edit-toggle {
  align-self: flex-start;
  border: 0;
  background: transparent;
  color: var(--color-primary);
  padding: 4px 0;
  cursor: pointer;
  font-size: var(--text-sm);
}

.edit-field {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.edit-field span {
  font-size: var(--text-xs);
  opacity: 0.65;
}

.edit-field textarea,
.edit-field input {
  width: 100%;
  box-sizing: border-box;
  min-height: 36px;
  border: 1px solid color-mix(in srgb, currentColor 14%, transparent);
  border-radius: 9px;
  background: var(--color-surface, transparent);
  color: inherit;
  padding: 7px 9px;
  font: inherit;
  resize: vertical;
}

.edit-field textarea {
  line-height: 1.6;
}

.edit-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
}

.edit-save {
  align-self: flex-start;
  min-height: 38px;
  border: 0;
  border-radius: 11px;
  background: var(--color-primary);
  color: var(--color-text-inverse);
  padding: 0 15px;
  cursor: pointer;
}

.edit-save:disabled {
  opacity: 0.5;
  cursor: default;
}

@media (max-width: 767px) {
  .edit-grid {
    grid-template-columns: 1fr;
  }
}
</style>
