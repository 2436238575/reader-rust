<template>
  <div class="home-view">
    <!-- Bookshelf View -->
    <div class="shelf-content">
      <!-- Shelf Header -->
      <div class="shelf-header">
        <h1 class="shelf-title">
          书架
          <span class="book-count">({{ shelfStore.filteredBooks.length }})</span>
        </h1>
        <div class="shelf-actions">
          <template v-if="shelfStore.editMode">
            <button
              class="btn shelf-btn"
              type="button"
              title="全选"
              aria-label="全选"
              @click="shelfStore.selectAll()"
            >
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                <path d="M9 11l3 3L22 4" />
                <path d="M21 12v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11" />
              </svg>
              <span class="shelf-btn-label">全选</span>
            </button>
            <button
              class="btn shelf-btn"
              type="button"
              title="取消全选"
              aria-label="取消全选"
              @click="shelfStore.clearSelection()"
            >
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                <rect x="3" y="3" width="18" height="18" rx="2" />
                <path d="M8 12h8" />
              </svg>
              <span class="shelf-btn-label">取消全选</span>
            </button>
          </template>
          <button
            class="btn shelf-btn"
            type="button"
            title="更新书架目录"
            aria-label="更新书架目录"
            :disabled="shelfTocUpdating"
            @click="handleRefreshShelfToc"
          >
            <svg
              :class="{ spinning: shelfTocUpdating }"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
            >
              <path d="M21 12a9 9 0 1 1-3-6.7" />
              <path d="M21 3v6h-6" />
            </svg>
            <span class="shelf-btn-label">{{
              shelfTocUpdating ? shelfTocProgress || '更新中' : '更新目录'
            }}</span>
          </button>
          <button
            class="btn shelf-btn"
            type="button"
            title="导入本地书"
            aria-label="导入本地书"
            @click="triggerLocalBookUpload"
            :disabled="localBookUploading"
          >
            <svg
              v-if="!localBookUploading"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
            >
              <path d="M12 3v12" />
              <path d="m7 8 5-5 5 5" />
              <path d="M5 21h14" />
            </svg>
            <svg
              v-else
              class="spinning"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
            >
              <path d="M21 12a9 9 0 0 0-15.55-6.2L3 8" />
              <path d="M3 3v5h5" />
            </svg>
            <span class="shelf-btn-label">{{ localBookUploading ? '导入中' : '导入本地书' }}</span>
          </button>
          <button
            class="btn shelf-btn"
            type="button"
            title="分组管理"
            aria-label="分组管理"
            @click="showGroupManager = true"
          >
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
              <path d="M4 7h6l2 2h8v8a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V9a2 2 0 0 1 2-2Z" />
              <path d="M8 13h8" />
            </svg>
            <span class="shelf-btn-label">分组管理</span>
          </button>
          <button
            class="btn shelf-btn"
            type="button"
            :class="{ 'btn-primary': shelfStore.editMode }"
            :title="shelfStore.editMode ? '完成' : '编辑'"
            :aria-label="shelfStore.editMode ? '完成' : '编辑'"
            @click="toggleEditMode"
          >
            <svg
              v-if="shelfStore.editMode"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
            >
              <path d="M20 6 9 17l-5-5" />
            </svg>
            <svg v-else viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
              <path d="M12 20h9" />
              <path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4Z" />
            </svg>
            <span class="shelf-btn-label">{{ shelfStore.editMode ? '完成' : '编辑' }}</span>
          </button>
        </div>
      </div>

      <input
        ref="localBookFileInputRef"
        type="file"
        accept=".txt,.epub,text/plain,application/epub+zip"
        class="hidden-input"
        @change="handleLocalBookFileChange"
      />

      <!-- Group Tabs -->
      <div v-if="shelfStore.showGroupTabs" class="group-tabs">
        <div class="tabs-scroll">
          <button
            v-for="group in shelfStore.displayGroups"
            :key="group.groupId"
            class="tab-item"
            :class="{ active: shelfStore.activeGroupId === group.groupId }"
            @click="shelfStore.activeGroupId = group.groupId"
          >
            {{ group.groupName }}
          </button>
        </div>
      </div>

      <!-- Book Grid -->
      <div class="shelf-grid-wrapper" ref="shelfScrollRef">
        <BookGrid
          :books="shelfStore.filteredBooks"
          :edit-mode="shelfStore.editMode"
          :selected-ids="shelfStore.selectedBookIds"
          :loading="shelfStore.loading"
          :sortable="!shelfStore.editMode && !shelfStore.loading && !shelfStore.sorting"
          empty-text="书架空空如也，搜索添加新书吧"
          @click="handleBookClick"
          @info="handleBookInfo"
          @delete="handleDeleteBook"
          @ai="handleBookAi"
          @select="handleSelectBook"
          @reorder="handleReorderBooks"
        />
      </div>

      <!-- Batch Toolbar -->
      <Transition name="slide-up">
        <div
          v-if="shelfStore.editMode && shelfStore.selectedBookIds.size > 0"
          class="batch-toolbar"
        >
          <div class="batch-info">
            已选中 <span>{{ shelfStore.selectedBookIds.size }}</span> 本书
          </div>
          <div class="batch-actions">
            <button class="btn" :disabled="bulkWorking" @click="handleBulkMove">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                <path d="M12 5v14M5 12h14" />
              </svg>
              移动分组
            </button>
            <button class="btn btn-danger" :disabled="bulkWorking" @click="handleBulkDelete">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                <path
                  d="M3 6h18M19 6v14a3 3 0 0 1-3-3H7c-1 0-2-1-2-2V6M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"
                />
              </svg>
              批量删除
            </button>
          </div>
        </div>
      </Transition>
    </div>

    <!-- Book Detail Modal -->
    <BookDetailModal v-model="showDetail" :book="selectedBook" />

    <!-- Group Select Modal -->
    <GroupSelectModal v-model="showGroupSelect" @select="handleSetGroup" />
    <GroupManagerModal v-model="showGroupManager" />
  </div>
</template>

<script setup lang="ts">
import { ref, onMounted, onActivated } from 'vue'
import { usePreserveScroll } from '../composables/usePreserveScroll'
import { useRouter } from 'vue-router'
import { useBookshelfStore } from '../stores/bookshelf'
import { useReaderContentStore } from '../stores/readerContent'
import { useAppStore } from '../stores/app'
import { useOpenBook } from '../composables/useOpenBook'
import { uploadEpubBook, uploadTxtBook, refreshShelfToc, asShelfTocSummary } from '../api/bookshelf'
import { runTask } from '../api/tasks'
import { isLocalBook } from '../utils/localBook'
import BookGrid from '../components/BookGrid.vue'
import BookDetailModal from '../components/BookDetailModal.vue'
import GroupSelectModal from '../components/bookshelf/GroupSelectModal.vue'
import GroupManagerModal from '../components/bookshelf/GroupManagerModal.vue'
import type { Book, SearchBook } from '../types'

const router = useRouter()
const shelfStore = useBookshelfStore()
const contentStore = useReaderContentStore()
const appStore = useAppStore()
const { openBook } = useOpenBook()

const showDetail = ref(false)
const showGroupSelect = ref(false)
const showGroupManager = ref(false)
const selectedBook = ref<Book | SearchBook | null>(null)
const localBookFileInputRef = ref<HTMLInputElement | null>(null)
const localBookUploading = ref(false)
const shelfTocUpdating = ref(false)
const shelfTocProgress = ref('')

// 保活恢复时 Chromium 已丢失内部滚动位置，手动回填
const shelfScrollRef = ref<HTMLElement>()
usePreserveScroll(() => shelfScrollRef.value)

onMounted(async () => {
  await appStore.fetchUserInfo()
  if (!appStore.isOnline) {
    const restored = await contentStore.restorePersistedSession()
    if (restored) {
      appStore.showToast('已恢复上次阅读的书籍', 'success')
      router.replace('/reader')
    }
  }
})

// 保活页面：onActivated 在首次挂载与每次返回时都触发（onMounted 在保活复用时不再触发）。
// 书架带脏标记：进度/缓存章数等展示数据变了才会标脏（脏标记初始为 true，首载必拉），
// 零改动的返回不再全量重拉
onActivated(async () => {
  if (!shelfStore.shelfDirty) return
  // 首载失败不能静默：否则用户看到「书架空空如也」的误导性空态
  const results = await Promise.allSettled([shelfStore.fetchBooks(), shelfStore.fetchGroups()])
  const failed = results.find((r): r is PromiseRejectedResult => r.status === 'rejected')
  if (failed) {
    // 失败可能只是分组这一路：fetchBooks 成功会清掉脏标记，这里必须补回来，
    // 否则下次激活会直接跳过，分组列表一直空着
    shelfStore.markShelfDirty()
    appStore.showToast((failed.reason as Error)?.message || '书架加载失败', 'error')
  }
})

function triggerLocalBookUpload() {
  if (localBookUploading.value) return
  localBookFileInputRef.value?.click()
}

/** 主动更新书架目录：后台任务逐本刷新，完成后重拉书架元数据。 */
async function handleRefreshShelfToc() {
  if (shelfTocUpdating.value) return
  const networkBooks = shelfStore.books.filter((book) => !isLocalBook(book))
  if (!networkBooks.length) {
    appStore.showToast('书架里没有可更新的网络书', 'warning')
    return
  }
  if (!confirm(`将更新 ${networkBooks.length} 本书的目录，可能需要一段时间，是否继续？`)) {
    return
  }
  shelfTocUpdating.value = true
  shelfTocProgress.value = '准备中'
  let problemMessage = ''
  try {
    const bookIds = networkBooks
      .map((book) => book.bookId)
      .filter((id): id is string => Boolean(id))
    // 接口对显式 bookIds 有 1000 上限；超大书架直接省略，让服务端按全架选
    const task = await refreshShelfToc(bookIds.length > 1000 ? undefined : bookIds)
    runTask(task, {
      cancelOnClose: false,
      onProgress: (progress) => {
        shelfTocProgress.value = progress.total
          ? `${progress.done}/${progress.total}`
          : '更新中'
      },
      onError: (problem) => {
        problemMessage = problem.detail || problem.title || ''
      },
      onDone: async (state, result) => {
        shelfTocUpdating.value = false
        shelfTocProgress.value = ''
        if (state === 'succeeded') {
          const summary = asShelfTocSummary(result)
          shelfStore.markShelfDirty()
          await shelfStore.fetchBooks().catch(() => undefined)
          const parts: string[] = []
          if (summary) {
            if (summary.updated) parts.push(`有更新 ${summary.updated} 本`)
            if (summary.unchanged) parts.push(`无变化 ${summary.unchanged} 本`)
            if (summary.failed) parts.push(`失败 ${summary.failed} 本`)
            if (summary.skipped) parts.push(`跳过 ${summary.skipped} 本`)
            if (summary.failed && summary.errors?.[0]) parts.push(summary.errors[0])
          }
          appStore.showToast(
            parts.length ? `目录更新完成：${parts.join('，')}` : '目录更新完成',
            summary?.failed ? 'warning' : 'success'
          )
        } else if (state === 'cancelled') {
          appStore.showToast('目录更新已取消', 'warning')
        } else {
          appStore.showToast(problemMessage || '目录更新失败', 'error')
        }
      },
    })
  } catch (error) {
    shelfTocUpdating.value = false
    shelfTocProgress.value = ''
    appStore.showToast((error as Error)?.message || '目录更新失败', 'error')
  }
}

async function handleLocalBookFileChange(event: Event) {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0]
  input.value = ''
  if (!file) return

  const lowerName = file.name.toLowerCase()
  if (!lowerName.endsWith('.txt') && !lowerName.endsWith('.epub')) {
    appStore.showToast('只支持导入 .txt 或 .epub 文件', 'warning')
    return
  }

  localBookUploading.value = true
  try {
    const book = lowerName.endsWith('.epub')
      ? await uploadEpubBook(file)
      : await uploadTxtBook(file)
    await shelfStore.fetchBooks()
    appStore.showToast(`已导入《${book.name}》`, 'success')
    await handleBookClick(book)
  } catch (e: unknown) {
    appStore.showToast((e as Error).message || '本地书导入失败', 'error')
  } finally {
    localBookUploading.value = false
  }
}

async function handleBookClick(book: Book | SearchBook) {
  await openBook(book)
}

function handleBookInfo(book: Book | SearchBook) {
  selectedBook.value = book
  showDetail.value = true
}

// 选择集按 bookId 键控；书没有 bookId（不应出现在书架）时忽略
function handleSelectBook(book: Book | SearchBook) {
  if (book.bookId) {
    shelfStore.toggleSelection(book.bookId)
  }
}

function handleBookAi(book: Book | SearchBook) {
  const currentBook = book as Book
  router.push({
    name: 'ai-book',
    query: { bookUrl: currentBook.bookUrl },
  })
}

async function handleDeleteBook(book: Book | SearchBook) {
  const b = book as Book
  if (!confirm(`确定从书架删除 "${b.name}"？`)) return
  try {
    await shelfStore.removeBook(b)
    appStore.showToast(`已删除 "${b.name}"`, 'success')
  } catch (e: unknown) {
    appStore.showToast((e as Error).message, 'error')
  }
}

function toggleEditMode() {
  shelfStore.editMode = !shelfStore.editMode
  if (!shelfStore.editMode) {
    shelfStore.clearSelection()
  }
}

// 批量操作进行中：请求未落地前挡住重复点击（串行 N 个请求，连点会交错）
const bulkWorking = ref(false)

async function handleBulkDelete() {
  if (bulkWorking.value) return
  const count = shelfStore.selectedBookIds.size
  if (!confirm(`确定删除选中的 ${count} 本书？`)) return
  bulkWorking.value = true
  try {
    await shelfStore.bulkDelete()
    appStore.showToast(`成功删除 ${count} 本书`, 'success')
  } catch (e: any) {
    appStore.showToast(e.message, 'error')
  } finally {
    bulkWorking.value = false
  }
}

async function handleBulkMove() {
  showGroupSelect.value = true
}

async function handleSetGroup(groupId: number) {
  if (bulkWorking.value) return
  const count = shelfStore.selectedBookIds.size
  bulkWorking.value = true
  try {
    await shelfStore.bulkSetGroup(groupId)
    appStore.showToast(`成功将 ${count} 本书移至新分组`, 'success')
  } catch (e: any) {
    appStore.showToast(e.message, 'error')
  } finally {
    bulkWorking.value = false
  }
}
async function handleReorderBooks(payload: { draggedId: string; targetId: string }) {
  try {
    await shelfStore.reorderBooks(payload.draggedId, payload.targetId)
  } catch (e: any) {
    appStore.showToast(e.message || '排序失败', 'error')
  }
}
</script>

<style scoped>
.home-view {
  height: 100%;
  min-height: 0;
  overflow: hidden;
  scrollbar-width: none;
  -ms-overflow-style: none;
}

.home-view::-webkit-scrollbar {
  display: none;
}

.shelf-content {
  height: 100%;
  max-width: var(--content-max-width);
  margin: 0 auto;
  padding: 0 var(--space-6);
  display: flex;
  flex-direction: column;
  min-height: 0;
}

.hidden-input {
  display: none;
}

.shelf-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: var(--space-6) 0 var(--space-3);
}

.shelf-title {
  font-size: var(--text-xl);
  font-weight: 700;
  letter-spacing: -0.02em;
}

.book-count {
  font-size: var(--text-base);
  font-weight: 400;
  color: var(--color-text-tertiary);
}

.shelf-actions {
  display: flex;
  gap: var(--space-2);
  align-items: center;
}

.shelf-btn .spinning {
  animation: shelf-spin 0.9s linear infinite;
}

@keyframes shelf-spin {
  from {
    transform: rotate(0deg);
  }
  to {
    transform: rotate(360deg);
  }
}

.group-tabs {
  border-bottom: 2px solid var(--color-border-light);
  margin-bottom: var(--space-2);
}

.tabs-scroll {
  display: flex;
  gap: 0;
  overflow-x: auto;
  scrollbar-width: none;
  -ms-overflow-style: none;
}

.tabs-scroll::-webkit-scrollbar {
  display: none;
}

.tab-item {
  padding: var(--space-3) var(--space-5);
  font-size: var(--text-sm);
  font-weight: 500;
  color: var(--color-text-tertiary);
  white-space: nowrap;
  position: relative;
  transition: color var(--duration-fast);
  border-bottom: 2px solid transparent;
  margin-bottom: -2px;
}

.tab-item:hover {
  color: var(--color-text-secondary);
}

.tab-item.active {
  color: var(--color-primary);
  border-bottom-color: var(--color-primary);
}

.shelf-grid-wrapper {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding-bottom: calc(var(--bottom-nav-clearance) + var(--space-6));
  scrollbar-width: none;
  -ms-overflow-style: none;
}

.shelf-grid-wrapper::-webkit-scrollbar {
  display: none;
}

.batch-toolbar {
  position: fixed;
  bottom: calc(var(--bottom-nav-clearance) + var(--space-4));
  left: 50%;
  transform: translateX(-50%);
  background: var(--color-bg-elevated);
  border: 1px solid var(--color-border);
  box-shadow: var(--shadow-xl);
  border-radius: var(--radius-2xl);
  padding: var(--space-3) var(--space-6);
  display: flex;
  align-items: center;
  gap: var(--space-8);
  z-index: calc(var(--z-sticky) + 5);
  backdrop-filter: blur(12px);
}

.batch-info {
  font-size: var(--text-sm);
  color: var(--color-text-secondary);
}

.batch-info span {
  font-weight: 700;
  color: var(--color-primary);
  margin: 0 4px;
}

.batch-actions {
  display: flex;
  gap: var(--space-2);
}

/* slide-up transition */
.slide-up-enter-active,
.slide-up-leave-active {
  transition: all var(--duration-normal) var(--ease-out);
}
.slide-up-enter-from,
.slide-up-leave-to {
  opacity: 0;
  transform: translate(-50%, 20px);
}

@media (max-width: 640px) {
  .shelf-content {
    padding: 0 var(--space-4);
  }

  .shelf-header {
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-5) 0 var(--space-3);
  }

  .shelf-title {
    flex: 0 0 auto;
    font-size: var(--text-xl);
  }

  .shelf-actions {
    flex: 1 1 auto;
    justify-content: flex-end;
    min-width: 0;
    overflow-x: auto;
    scrollbar-width: none;
    -ms-overflow-style: none;
  }

  .shelf-actions::-webkit-scrollbar {
    display: none;
  }

  .shelf-btn {
    width: 42px;
    min-width: 42px;
    height: 42px;
    min-height: 42px;
    padding: 0;
    border-radius: var(--radius-lg);
  }

  .shelf-btn svg {
    width: 19px;
    height: 19px;
  }

  .shelf-btn-label {
    position: absolute;
    width: 1px;
    height: 1px;
    padding: 0;
    margin: -1px;
    overflow: hidden;
    clip: rect(0, 0, 0, 0);
    white-space: nowrap;
    border: 0;
  }

  .batch-toolbar {
    width: calc(100% - var(--space-8));
    bottom: calc(var(--bottom-nav-clearance) + var(--space-3));
    gap: var(--space-4);
    justify-content: space-between;
  }
  .batch-info {
    display: none;
  }
}
</style>
