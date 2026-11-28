<template>
  <Transition name="fade">
    <div
      v-if="show"
      class="reader-search-panel"
      :style="{ background: theme.popup, color: theme.fontColor }"
    >
      <div class="reader-search-header">
        <div class="reader-search-title">搜索</div>
        <button @click="$emit('close')" class="close-search">×</button>
      </div>
      <div class="search-scope-row">
        <button
          class="scope-btn"
          :class="{ active: scope === 'chapter' }"
          @click="$emit('update:scope', 'chapter')"
        >
          当前章
        </button>
        <button
          class="scope-btn"
          :class="{ active: scope === 'book' }"
          @click="$emit('update:scope', 'book')"
        >
          全书
        </button>
      </div>
      <div class="reader-search-form">
        <input
          :value="query"
          :placeholder="scope === 'book' ? '搜索全书内容...' : '搜索当前章节内容...'"
          ref="inputRef"
          @input="$emit('update:query', ($event.target as HTMLInputElement).value)"
          @keyup.enter="$emit('search')"
        />
        <button class="search-submit" @click="$emit('search')" :disabled="!query || loading">
          {{ loading ? '搜索中' : '搜索' }}
        </button>
      </div>
      <div class="search-status-row">
        <span v-if="count && scope === 'chapter'">{{ activeIndex + 1 }} / {{ count }}</span>
        <span v-else class="search-status-text" :class="{ warning }">{{ status }}</span>
        <div class="search-actions" v-if="scope === 'chapter'">
          <button @click="$emit('prev')" :disabled="!count">↑</button>
          <button @click="$emit('next')" :disabled="!count">↓</button>
        </div>
      </div>
      <div class="reader-search-results" ref="resultsRef">
        <div v-if="!query" class="search-empty">输入关键词开始搜索</div>
        <div v-else-if="!results.length && !loading && !loadingMore" class="search-empty">
          没有匹配内容
        </div>
        <button
          v-for="(result, idx) in results"
          :key="`${result.chapterIndex}-${idx}-${result.snippet}`"
          class="search-result-item"
          :class="{ active: scope === 'chapter' && idx === activeIndex }"
          @click="$emit('jump', result, idx)"
        >
          <div class="search-result-title">
            {{ result.chapterTitle }}
            <span v-if="result.edited" class="search-result-edited">已编辑</span>
          </div>
          <div class="search-result-snippet">{{ result.snippet }}</div>
        </button>

        <!-- 滚动到底自动加载下一页（与评论面板同一套哨兵 + 按钮兜底） -->
        <div
          v-if="scope === 'book' && hasMore"
          ref="sentinelRef"
          class="search-sentinel"
          aria-hidden="true"
        ></div>
        <button
          v-if="scope === 'book' && hasMore"
          class="search-more"
          :disabled="loading || loadingMore"
          @click="$emit('load-more')"
        >
          {{ loadingMore ? '加载中...' : '加载更多' }}
        </button>
      </div>
    </div>
  </Transition>
</template>

<script setup lang="ts">
import { ref, watch } from 'vue'
import type { ReaderSearchScope, SearchResultItem } from '../../composables/useReaderSearch'
import type { ThemePreset } from '../../utils/readerTheme'

const props = defineProps<{
  show: boolean
  theme: ThemePreset | { popup: string; fontColor: string }
  query: string
  results: SearchResultItem[]
  activeIndex: number
  count: number
  status: string
  /** 搜索范围：当前章（客户端匹配）/ 全书（书源检索，失败回退缓存） */
  scope: ReaderSearchScope
  /** 全书检索进行中 */
  loading: boolean
  /** 全书搜索结果还有下一页 */
  hasMore: boolean
  /** 正在加载下一页 */
  loadingMore: boolean
  /** 全书搜索回退缓存：状态文案用警示色提示结果可能不完整 */
  warning: boolean
}>()

const emit = defineEmits<{
  close: []
  search: []
  next: []
  prev: []
  'update:query': [value: string]
  'update:scope': [value: ReaderSearchScope]
  jump: [result: SearchResultItem, idx: number]
  'load-more': []
}>()

const inputRef = ref<HTMLInputElement>()
const resultsRef = ref<HTMLElement>()
const sentinelRef = ref<HTMLElement>()

/** 滚动到结果列表底部附近自动拉下一页；按钮保留作兜底（IO 不可用/手动点）。 */
function onSentinelVisible(entries: IntersectionObserverEntry[]) {
  if (!entries.some((entry) => entry.isIntersecting)) return
  if (!props.show || props.scope !== 'book' || !props.hasMore) return
  if (props.loading || props.loadingMore) return
  emit('load-more')
}

watch(sentinelRef, (el, _, onCleanup) => {
  if (!el || typeof IntersectionObserver === 'undefined') return
  const observer = new IntersectionObserver(onSentinelVisible, {
    root: resultsRef.value ?? null,
    rootMargin: '120px',
  })
  observer.observe(el)
  onCleanup(() => observer.disconnect())
})

watch(
  () => props.show,
  (visible) => {
    if (visible) {
      setTimeout(() => inputRef.value?.focus(), 0)
    }
  }
)
</script>

<style scoped>
.reader-search-panel {
  position: fixed;
  top: calc(24px + var(--safe-area-top));
  right: 80px;
  width: min(420px, calc(100vw - 120px));
  padding: 14px 16px;
  border-radius: 16px;
  box-shadow: 0 4px 20px rgba(0, 0, 0, 0.15);
  display: flex;
  flex-direction: column;
  gap: 12px;
  z-index: 30;
  border: 1px solid rgba(0, 0, 0, 0.05);
}

.reader-search-header,
.search-status-row,
.reader-search-form {
  display: flex;
  align-items: center;
}

.reader-search-header,
.search-status-row {
  justify-content: space-between;
  gap: 12px;
}

.reader-search-title {
  font-size: var(--text-base);
  font-weight: 700;
}

.reader-search-form {
  gap: 10px;
}

.reader-search-form input {
  flex: 1;
  min-width: 0;
  background: rgba(0, 0, 0, 0.04);
  border: 1px solid rgba(0, 0, 0, 0.06);
  outline: none;
  color: inherit;
  font-size: var(--text-base);
  padding: 11px 12px;
  border-radius: 12px;
}

.search-submit {
  border: none;
  border-radius: 12px;
  background: var(--color-primary);
  color: var(--color-text-inverse);
  font-size: var(--text-sm);
  padding: 11px 14px;
  cursor: pointer;
}

.search-submit:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}

.reader-search-results {
  max-height: min(48vh, 420px);
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.search-result-item {
  border: 1px solid rgba(0, 0, 0, 0.06);
  background: rgba(0, 0, 0, 0.02);
  color: inherit;
  border-radius: 12px;
  padding: 10px 12px;
  text-align: left;
  cursor: pointer;
}

.search-result-item.active {
  border-color: var(--color-primary);
  background: color-mix(in srgb, var(--color-primary) 8%, transparent);
}

.search-result-title {
  font-size: var(--text-sm);
  font-weight: 700;
  margin-bottom: 4px;
}

/* 命中的是编辑版章节：沿用目录徽章的口径（琥珀色小标签） */
.search-result-edited {
  display: inline-block;
  margin-left: 6px;
  padding: 0 6px;
  border-radius: 4px;
  font-size: var(--text-xs);
  font-weight: 500;
  line-height: 18px;
  vertical-align: 1px;
  color: #b45309;
  background: rgba(217, 119, 6, 0.14);
}

.search-result-snippet {
  font-size: var(--text-xs);
  line-height: 1.55;
  opacity: 0.78;
  word-break: break-all;
}

.search-empty {
  text-align: center;
  opacity: 0.55;
  padding: 28px 12px;
  font-size: var(--text-sm);
}

/* 与评论面板同款：哨兵负责滚动自动加载，按钮兜底 */
.search-sentinel {
  height: 1px;
  pointer-events: none;
}

.search-more {
  display: block;
  width: 100%;
  padding: 9px;
  color: var(--color-primary);
  background: transparent;
  border: 1px solid var(--color-primary-border);
  border-radius: 10px;
  font-size: var(--text-xs);
  cursor: pointer;
}

.search-more:disabled {
  opacity: 0.6;
  cursor: default;
}

.search-scope-row {
  display: flex;
  gap: 8px;
}

.scope-btn {
  flex: 1;
  border: 1px solid rgba(0, 0, 0, 0.08);
  background: transparent;
  color: inherit;
  padding: 6px 0;
  border-radius: 8px;
  font-size: var(--text-xs);
  cursor: pointer;
  opacity: 0.7;
}

.scope-btn.active {
  background: var(--color-primary);
  border-color: var(--color-primary);
  color: var(--color-text-inverse);
  opacity: 1;
}

.search-status-text {
  font-size: var(--text-xs);
  opacity: 0.7;
  line-height: 1.5;
}

/* 书源检索失败回退缓存：提示结果可能不完整（琥珀色与「已编辑」徽章同族） */
.search-status-text.warning {
  color: #b45309;
  opacity: 1;
}

.search-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: var(--text-xs);
  opacity: 0.8;
}

.search-actions button {
  background: rgba(0, 0, 0, 0.05);
  border: none;
  width: 24px;
  height: 24px;
  border-radius: 4px;
  cursor: pointer;
  color: inherit;
}

.close-search {
  border: none;
  background: transparent;
  color: inherit;
  font-size: var(--text-xl);
  line-height: 1;
  opacity: 0.65;
  border-radius: var(--radius-md);
  cursor: pointer;
}

.close-search:hover {
  background: var(--color-bg-hover);
  opacity: 1;
}

@media (max-width: 767px) {
  .reader-search-panel {
    top: auto;
    bottom: calc(80px + var(--safe-area-bottom));
    right: 16px;
    left: 16px;
    width: auto;
  }
}
</style>
