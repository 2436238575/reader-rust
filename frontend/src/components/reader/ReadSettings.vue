<template>
  <div class="read-settings" :style="{ background: theme.popup, color: theme.fontColor }">
    <div class="settings-header">
      <h3 class="settings-title">设置</h3>
      <button class="reset-btn" @click="configStore.resetConfig()">重置为默认配置</button>
    </div>
    <div class="settings-sep"></div>

    <div class="settings-body">
      <!-- 阅读主题 -->
      <div class="setting-row">
        <label>阅读主题</label>
        <div class="theme-swatches">
          <button
            v-for="(t, i) in themePresets"
            :key="i"
            class="swatch"
            :class="{ active: configStore.themeIndex === i && !configStore.isNight }"
            :style="{ background: t.body }"
            @click="configStore.setThemeIndex(i)"
          >
            <svg
              v-if="configStore.themeIndex === i && !configStore.isNight"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="3"
            >
              <path d="M20 6 9 17l-5-5" />
            </svg>
          </button>
        </div>
      </div>

      <!-- 正文字体 -->
      <div class="setting-row">
        <label>正文字体</label>
        <div class="btn-group">
          <button
            v-for="f in fontPresets"
            :key="f.value"
            class="opt-btn"
            :class="{ active: config.fontFamily === f.value }"
            @click="configStore.updateConfig('fontFamily', f.value)"
          >
            {{ f.label }}
          </button>
        </div>
      </div>

      <!-- 简繁转换 -->
      <div class="setting-row">
        <label>简繁转换</label>
        <div class="btn-group">
          <button
            class="opt-btn"
            :class="{ active: config.chineseMode === 'simplified' }"
            @click="configStore.updateConfig('chineseMode', 'simplified')"
          >
            简体
          </button>
          <button
            class="opt-btn"
            :class="{ active: config.chineseMode === 'traditional' }"
            @click="configStore.updateConfig('chineseMode', 'traditional')"
          >
            繁体
          </button>
        </div>
      </div>

      <div class="settings-sep"></div>
      <!-- 预加载 -->
      <div class="setting-row">
        <label>预加载</label>
        <div class="btn-group">
          <button
            class="opt-btn"
            :class="{ active: config.enablePreload }"
            @click="configStore.updateConfig('enablePreload', true)"
          >
            开启
          </button>
          <button
            class="opt-btn"
            :class="{ active: !config.enablePreload }"
            @click="configStore.updateConfig('enablePreload', false)"
          >
            关闭
          </button>
        </div>
      </div>
      <!-- 字体大小 -->
      <div class="setting-row">
        <label>字体大小</label>
        <div class="stepper">
          <button class="step-btn" @click="step('fontSize', -1, 12, 32)">A-</button>
          <span class="step-val">{{ config.fontSize }}</span>
          <button class="step-btn" @click="step('fontSize', 1, 12, 32)">A+</button>
        </div>
      </div>

      <!-- 字体粗细 -->
      <div class="setting-row">
        <label>字体粗细</label>
        <div class="stepper">
          <button class="step-btn" @click="step('fontWeight', -100, 100, 900)">—</button>
          <span class="step-val">{{ config.fontWeight }}</span>
          <button class="step-btn" @click="step('fontWeight', 100, 100, 900)">+</button>
        </div>
      </div>

      <!-- 段落行高 -->
      <div class="setting-row">
        <label>段落行高</label>
        <div class="stepper">
          <button class="step-btn" @click="stepFloat('lineHeight', -0.1, 1.0, 3.0)">—</button>
          <span class="step-val">{{ config.lineHeight.toFixed(1) }}</span>
          <button class="step-btn" @click="stepFloat('lineHeight', 0.1, 1.0, 3.0)">+</button>
        </div>
      </div>

      <!-- 段落间距 -->
      <div class="setting-row">
        <label>段落间距</label>
        <div class="stepper">
          <button class="step-btn" @click="stepFloat('paragraphSpacing', -0.1, 0, 2.0)">—</button>
          <span class="step-val">{{ config.paragraphSpacing.toFixed(1) }}</span>
          <button class="step-btn" @click="stepFloat('paragraphSpacing', 0.1, 0, 2.0)">+</button>
        </div>
      </div>

      <div class="setting-row">
        <label>首行缩进</label>
        <div class="btn-group">
          <button
            class="opt-btn"
            :class="{ active: config.firstLineIndent }"
            @click="configStore.updateConfig('firstLineIndent', true)"
          >
            开启
          </button>
          <button
            class="opt-btn"
            :class="{ active: !config.firstLineIndent }"
            @click="configStore.updateConfig('firstLineIndent', false)"
          >
            关闭
          </button>
        </div>
      </div>

      <!-- 章节配图：书源配图规则取回的图 + 正文 HTML 里的 <img> -->
      <div class="setting-row">
        <label>章节配图</label>
        <div class="btn-group">
          <button
            class="opt-btn"
            :class="{ active: config.showChapterImages }"
            @click="configStore.updateConfig('showChapterImages', true)"
          >
            显示
          </button>
          <button
            class="opt-btn"
            :class="{ active: !config.showChapterImages }"
            @click="configStore.updateConfig('showChapterImages', false)"
          >
            隐藏
          </button>
        </div>
      </div>

      <!-- 编辑过章节的正文改动标记（绿/蓝竖线、红箭头、段内虚线） -->
      <div class="setting-row">
        <label>改动标记</label>
        <div class="btn-group">
          <button
            class="opt-btn"
            :class="{ active: config.showDiffMarks }"
            @click="configStore.updateConfig('showDiffMarks', true)"
          >
            显示
          </button>
          <button
            class="opt-btn"
            :class="{ active: !config.showDiffMarks }"
            @click="configStore.updateConfig('showDiffMarks', false)"
          >
            隐藏
          </button>
        </div>
      </div>

      <!-- 评论里回复的配图形态 -->
      <div class="setting-row">
        <label>回复配图</label>
        <div class="btn-group">
          <button
            class="opt-btn"
            :class="{ active: config.replyImageStyle === 'thumbnail' }"
            @click="configStore.updateConfig('replyImageStyle', 'thumbnail')"
          >
            缩略图
          </button>
          <button
            class="opt-btn"
            :class="{ active: config.replyImageStyle === 'link' }"
            @click="configStore.updateConfig('replyImageStyle', 'link')"
          >
            查看图片
          </button>
        </div>
      </div>

      <!-- 页面模式 -->
      <div class="setting-row">
        <label>页面模式</label>
        <div class="btn-group">
          <button
            class="opt-btn"
            :class="{ active: config.pageMode === 'auto' }"
            @click="configStore.updateConfig('pageMode', 'auto')"
          >
            自适应
          </button>
          <button
            class="opt-btn"
            :class="{ active: config.pageMode === 'mobile' }"
            @click="configStore.updateConfig('pageMode', 'mobile')"
          >
            手机模式
          </button>
        </div>
      </div>

      <!-- 页面宽度 -->
      <div class="setting-row">
        <label>页面宽度</label>
        <div class="stepper">
          <button class="step-btn" @click="step('pageWidth', -50, 400, 1200)">目-</button>
          <span class="step-val">{{ config.pageWidth }}</span>
          <button class="step-btn" @click="step('pageWidth', 50, 400, 1200)">目+</button>
        </div>
      </div>

      <div class="settings-sep"></div>

      <!-- 翻页方式 -->
      <div class="setting-row">
        <label>翻页方式</label>
        <div class="btn-group">
          <button
            class="opt-btn"
            :class="{ active: config.readMethod === '上下滑动' }"
            @click="configStore.updateConfig('readMethod', '上下滑动')"
          >
            上下滑动
          </button>
          <button
            class="opt-btn"
            :class="{ active: config.readMethod === '左右翻页' }"
            @click="configStore.updateConfig('readMethod', '左右翻页')"
          >
            左右翻页
          </button>
          <button
            class="opt-btn"
            :class="{ active: config.readMethod === '双页翻页' }"
            :disabled="!dualPageAvailable"
            :title="dualPageAvailable ? '' : '窗口宽度不足（需 ≥ 960px）'"
            @click="configStore.updateConfig('readMethod', '双页翻页')"
          >
            双页翻页
          </button>
          <button
            class="opt-btn"
            :class="{ active: config.readMethod === '上下滚动' }"
            @click="configStore.updateConfig('readMethod', '上下滚动')"
          >
            上下滚动
          </button>
          <button
            class="opt-btn"
            :class="{ active: config.readMethod === '上下滚动2' }"
            @click="configStore.updateConfig('readMethod', '上下滚动2')"
          >
            上下滚动2
          </button>
        </div>
      </div>

      <!-- 动画时长 -->
      <div class="setting-row">
        <label>动画时长</label>
        <div class="stepper">
          <button class="step-btn" @click="step('animateDuration', -50, 0, 1000)">—</button>
          <span class="step-val">{{ config.animateDuration }}</span>
          <button class="step-btn" @click="step('animateDuration', 50, 0, 1000)">+</button>
        </div>
      </div>

      <!-- 自动阅读 -->
      <div class="setting-row">
        <label>自动阅读</label>
        <button
          class="opt-btn wide"
          :class="{ active: store.isAutoScrolling }"
          @click="store.isAutoScrolling = !store.isAutoScrolling"
        >
          {{ store.isAutoScrolling ? '停止滚动' : '开启自动平滑滚动' }}
        </button>
      </div>

      <!-- 自动翻页模式 -->
      <div class="setting-row">
        <label>滚动方式</label>
        <div class="btn-group">
          <button
            class="opt-btn"
            :class="{ active: config.autoPageMode === 'pixel' }"
            @click="configStore.updateConfig('autoPageMode', 'pixel')"
          >
            像素滚动
          </button>
          <button
            class="opt-btn"
            :class="{ active: config.autoPageMode === 'paragraph' }"
            @click="configStore.updateConfig('autoPageMode', 'paragraph')"
          >
            段落滚动
          </button>
        </div>
      </div>

      <!-- 滚动像素 -->
      <div class="setting-row">
        <label>滚动像素</label>
        <div class="stepper">
          <button class="step-btn" @click="step('scrollPixel', -1, 1, 10)">—</button>
          <span class="step-val">{{ config.scrollPixel }}</span>
          <button class="step-btn" @click="step('scrollPixel', 1, 1, 10)">+</button>
        </div>
      </div>

      <!-- 滚动速度 -->
      <div class="setting-row">
        <label>垂直速度</label>
        <div class="stepper">
          <button class="step-btn" @click="step('pageSpeed', -100, 100, 5000)">—</button>
          <span class="step-val">{{ config.pageSpeed }}</span>
          <button class="step-btn" @click="step('pageSpeed', 100, 100, 5000)">+</button>
        </div>
      </div>

      <!-- 点击翻页 (全屏热区) -->
      <div class="setting-row">
        <label>点击翻页</label>
        <div class="btn-group">
          <button
            class="opt-btn"
            :class="{ active: config.clickAction === 'auto' }"
            @click="configStore.updateConfig('clickAction', 'auto')"
          >
            自动翻页
          </button>
          <button
            class="opt-btn"
            :class="{ active: config.clickAction === 'next' }"
            @click="configStore.updateConfig('clickAction', 'next')"
          >
            仅下滚
          </button>
          <button
            class="opt-btn"
            :class="{ active: config.clickAction === 'none' }"
            @click="configStore.updateConfig('clickAction', 'none')"
          >
            禁用
          </button>
        </div>
      </div>

      <!-- 选择文字 -->
      <div class="setting-row">
        <label>选择文字</label>
        <div class="btn-group">
          <button
            class="opt-btn"
            :class="{ active: config.selectAction === 'popup' }"
            @click="configStore.updateConfig('selectAction', 'popup')"
          >
            操作弹窗
          </button>
          <button
            class="opt-btn"
            :class="{ active: config.selectAction === 'contextmenu' }"
            @click="configStore.updateConfig('selectAction', 'contextmenu')"
          >
            右键菜单
          </button>
          <button
            class="opt-btn"
            :class="{ active: config.selectAction === 'ignore' }"
            @click="configStore.updateConfig('selectAction', 'ignore')"
          >
            忽略
          </button>
        </div>
      </div>

      <div class="settings-sep"></div>

      <!-- 朗读引擎 -->
      <div class="setting-row">
        <label>朗读引擎</label>
        <div class="btn-group">
          <button
            class="opt-btn"
            :class="{ active: store.speechConfig.provider === 'system' }"
            @click="store.setSpeechProvider('system')"
          >
            系统语音
          </button>
          <button
            class="opt-btn"
            :class="{ active: store.speechConfig.provider === 'openai' }"
            @click="store.setSpeechProvider('openai')"
          >
            OpenAI Speech
          </button>
          <button
            class="opt-btn"
            :class="{ active: store.speechConfig.provider === 'multi' }"
            @click="store.setSpeechProvider('multi')"
          >
            多发音人
          </button>
        </div>
      </div>

      <div v-if="store.speechConfig.provider === 'system'" class="setting-row setting-row-top">
        <label>朗读音源</label>
        <select
          class="voice-select"
          :value="store.speechConfig.voiceName"
          @change="handleVoiceChange"
        >
          <option value="">系统默认</option>
          <option v-for="voice in store.voiceList" :key="voice.name" :value="voice.name">
            {{ voice.name }} ({{ voice.lang }})
          </option>
        </select>
      </div>

      <template v-else-if="store.speechConfig.provider === 'openai'">
        <div class="setting-row">
          <label>模型来源</label>
          <div class="btn-group">
            <button
              class="opt-btn"
              :class="{ active: store.speechConfig.openaiSource === 'browser' }"
              @click="store.setOpenAISpeechSource('browser')"
            >
              浏览器
            </button>
            <button
              class="opt-btn"
              :class="{ active: store.speechConfig.openaiSource === 'server' }"
              :disabled="serverModelLoaded && !canUseServerSpeech"
              @click="selectOpenAISpeechSource('server')"
            >
              后端
            </button>
          </div>
        </div>

        <template v-if="store.speechConfig.openaiSource === 'browser'">
          <div class="setting-row setting-row-top">
            <label>语音参数</label>
            <button class="opt-btn" @click="appStore.showAiSettings = true">
              前往「AI 设置」配置
            </button>
          </div>
          <div class="setting-hint">
            服务地址、API Key、语音模型、音色、格式与请求模式统一在「设置 → 管理 → AI
            设置」里维护；URL 和 Key 仅保存在当前浏览器。
          </div>
        </template>

        <div v-else class="server-speech-note">
          <template v-if="canUseServerSpeech">
            使用服务端 env 里配置的 OpenAI Speech（AI_SPEECH_*）。
            请求由后端代理转发，浏览器接触不到 API Key。
          </template>
          <template v-else>
            后端语音模型未配置（需在服务端 env 设置 AI_SPEECH_*），或切回浏览器。
          </template>
        </div>
      </template>

      <div v-else class="server-speech-note">
        多发音人使用服务端配置的两套文字模型与
        MiMo，按整章生成并保存音频；角色表和生成任务在阅读器朗读面板中管理。
      </div>

      <div class="setting-row setting-row-top">
        <label>朗读语速</label>
        <div class="stepper">
          <button class="step-btn" @click="adjustSpeechRate(-0.1)">—</button>
          <span class="step-val">{{ store.speechConfig.speechRate.toFixed(1) }}</span>
          <button class="step-btn" @click="adjustSpeechRate(0.1)">+</button>
        </div>
      </div>

      <div v-if="store.speechConfig.provider === 'system'" class="setting-row">
        <label>朗读音调</label>
        <div class="stepper">
          <button class="step-btn" @click="adjustSpeechPitch(-0.1)">—</button>
          <span class="step-val">{{ store.speechConfig.speechPitch.toFixed(1) }}</span>
          <button class="step-btn" @click="adjustSpeechPitch(0.1)">+</button>
        </div>
      </div>

      <div class="setting-row setting-row-top">
        <label>定时停止</label>
        <div class="btn-group">
          <button
            class="opt-btn"
            :class="{ active: store.speechConfig.stopAfterMinutes === 0 }"
            @click="store.setSpeechStopTimer(0)"
          >
            关闭
          </button>
          <button
            class="opt-btn"
            :class="{ active: store.speechConfig.stopAfterMinutes === 15 }"
            @click="store.setSpeechStopTimer(15)"
          >
            15分钟
          </button>
          <button
            class="opt-btn"
            :class="{ active: store.speechConfig.stopAfterMinutes === 30 }"
            @click="store.setSpeechStopTimer(30)"
          >
            30分钟
          </button>
          <button
            class="opt-btn"
            :class="{ active: store.speechConfig.stopAfterMinutes === 60 }"
            @click="store.setSpeechStopTimer(60)"
          >
            60分钟
          </button>
          <button
            class="opt-btn"
            :class="{ active: store.speechConfig.stopAfterMinutes === 120 }"
            @click="store.setSpeechStopTimer(120)"
          >
            120分钟
          </button>
        </div>
      </div>

      <div class="settings-sep"></div>

      <!-- 更多操作 -->
      <div class="setting-row">
        <label>离线缓存</label>
        <button class="opt-btn wide" @click="store.openPanel('cache', 'settings')">
          批量缓存章节
        </button>
      </div>

      <div class="setting-row">
        <label>正文版本</label>
        <div class="btn-group">
          <button
            class="opt-btn"
            :class="{ active: config.contentVersion === 'edited' }"
            @click="configStore.updateConfig('contentVersion', 'edited')"
          >
            默认版本
          </button>
          <button
            class="opt-btn"
            :class="{ active: config.contentVersion === 'upstream' }"
            @click="configStore.updateConfig('contentVersion', 'upstream')"
          >
            上游原版
          </button>
        </div>
      </div>
      <div class="setting-hint">
        默认版本按「正文历史」里选中的版本显示；没选过时用户版本优先，没有再取最新上游。上游原版只是本次预览，不改变选择。
      </div>

      <div class="setting-row">
        <label>本章改动</label>
        <button class="opt-btn wide" :disabled="!currentChapterEdited" @click="emit('viewDiff')">
          {{ currentChapterEdited ? '查看与上游的差异' : '本章未修改' }}
        </button>
      </div>

      <div class="setting-row">
        <label>内容净化</label>
        <button class="opt-btn wide" @click="store.openPanel('rule', 'settings')">
          管理净化规则
        </button>
      </div>

      <div class="setting-row">
        <label>关键词高亮</label>
        <button class="opt-btn wide" @click="store.openPanel('keyword', 'settings')">
          管理关键词标记
        </button>
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, onBeforeUnmount, ref } from 'vue'
import { useReaderStore } from '../../stores/reader'
import { useReaderConfigStore } from '../../stores/readerConfig'
import { themePresets, fontPresets } from '../../utils/readerTheme'
import { useAiBookStore } from '../../stores/aiBook'
import { useAppStore } from '../../stores/app'
import { DUAL_PAGE_MIN_WIDTH } from '../../composables/useHorizontalPaging'

const store = useReaderStore()
const configStore = useReaderConfigStore()
const aiBookStore = useAiBookStore()
const appStore = useAppStore()

const emit = defineEmits<{
  /** 「查看本章改动」入口（diff 面板） */
  viewDiff: []
}>()

/** 当前章是否有编辑版（目录徽章同源） */
const currentChapterEdited = computed(() => {
  const chapter = store.currentChapter
  return !!chapter && store.editedChapterKeys.has(chapter.url)
})
const config = computed(() => configStore.config)
const theme = computed(() => configStore.currentTheme)
const serverModelLoaded = ref(false)
const canUseServerSpeech = computed(() => Boolean(aiBookStore.serverModelStatus?.speechReady))

// 双页翻页只在窗口宽度足够时可选（阅读器里过窄会自动退回单页）
const windowWidth = ref(typeof window !== 'undefined' ? window.innerWidth : 1024)
const dualPageAvailable = computed(() => windowWidth.value >= DUAL_PAGE_MIN_WIDTH)
function trackWindowWidth() {
  windowWidth.value = window.innerWidth
}
onMounted(() => window.addEventListener('resize', trackWindowWidth))
onBeforeUnmount(() => window.removeEventListener('resize', trackWindowWidth))

function step(
  key: 'fontSize' | 'fontWeight' | 'pageWidth' | 'animateDuration' | 'scrollPixel' | 'pageSpeed',
  delta: number,
  min: number,
  max: number
) {
  const val = Math.max(min, Math.min(max, (config.value[key] as number) + delta))
  configStore.updateConfig(key, val)
}

function stepFloat(
  key: 'lineHeight' | 'paragraphSpacing',
  delta: number,
  min: number,
  max: number
) {
  const val = Math.max(
    min,
    Math.min(max, parseFloat(((config.value[key] as number) + delta).toFixed(1)))
  )
  configStore.updateConfig(key, val)
}

function adjustSpeechRate(delta: number) {
  const val = Math.max(
    0.5,
    Math.min(3, parseFloat((store.speechConfig.speechRate + delta).toFixed(1)))
  )
  store.setSpeechRate(val)
}

function adjustSpeechPitch(delta: number) {
  const val = Math.max(
    0.5,
    Math.min(2, parseFloat((store.speechConfig.speechPitch + delta).toFixed(1)))
  )
  store.setSpeechPitch(val)
}

function handleVoiceChange(event: Event) {
  const target = event.target as HTMLSelectElement | null
  store.setVoiceName(target?.value || '')
}

async function selectOpenAISpeechSource(source: 'browser' | 'server') {
  if (source === 'browser') {
    store.setOpenAISpeechSource('browser')
    return
  }
  if (!serverModelLoaded.value) {
    await aiBookStore.loadServerModelStatus({ force: true })
    serverModelLoaded.value = true
  }
  if (!canUseServerSpeech.value) {
    store.setOpenAISpeechSource('browser')
    appStore.showToast('后端未启用语音模型，请在服务端 env 配置 AI_SPEECH_*', 'warning')
    return
  }
  store.setOpenAISpeechSource('server')
}

onMounted(async () => {
  store.fetchVoices()
  await aiBookStore.loadServerModelStatus({ force: true })
  serverModelLoaded.value = true
  if (store.speechConfig.openaiSource === 'server' && !canUseServerSpeech.value) {
    store.setOpenAISpeechSource('browser')
  }
})
</script>

<style scoped>
.read-settings {
  width: 100%;
  height: 100%;
  overflow-y: auto;
  padding: 24px;
  transition:
    background 0.3s,
    color 0.3s;
  -webkit-overflow-scrolling: touch;
}

.settings-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 8px;
}

.settings-title {
  font-size: var(--text-xl);
  font-weight: 700;
}

.settings-sep {
  height: 1px;
  background: currentColor;
  opacity: 0.08;
  margin: 16px 0;
  width: 60px;
}

.settings-sep:first-of-type {
  background: var(--color-primary);
  opacity: 1;
  height: 3px;
  border-radius: 2px;
}

.reset-btn {
  padding: 6px 16px;
  border-radius: 20px;
  border: 1px solid var(--color-primary);
  color: var(--color-primary);
  font-size: var(--text-sm);
  font-weight: 500;
  transition: all 0.2s;
  background: transparent;
}

.reset-btn:hover {
  background: var(--color-primary);
  color: white;
}

.settings-body {
  display: flex;
  flex-direction: column;
  gap: 20px;
}

.setting-row {
  display: flex;
  align-items: center;
  gap: 20px;
}

.setting-row-top {
  align-items: flex-start;
}

.setting-row label {
  min-width: 70px;
  font-size: var(--text-base);
  font-weight: 500;
  opacity: 0.7;
  flex-shrink: 0;
}

.voice-select {
  flex: 1;
  min-width: 0;
  padding: 10px 12px;
  border-radius: 12px;
  border: 1px solid rgba(0, 0, 0, 0.08);
  background: rgba(255, 255, 255, 0.6);
  color: inherit;
}

.setting-hint {
  margin-top: -8px;
  padding-left: 90px;
  font-size: var(--text-xs);
  line-height: 1.5;
  opacity: 0.65;
}

.server-speech-note {
  margin-left: 90px;
  padding: 12px 14px;
  border-radius: 12px;
  border: 1px solid color-mix(in srgb, var(--color-primary) 18%, transparent);
  background: color-mix(in srgb, var(--color-primary) 8%, transparent);
  font-size: var(--text-xs);
  line-height: 1.6;
  color: inherit;
}

/* Theme swatches */
.theme-swatches {
  display: flex;
  gap: 10px;
  flex-wrap: wrap;
}

.swatch {
  width: 34px;
  height: 34px;
  border-radius: 50%;
  border: 2px solid transparent;
  cursor: pointer;
  transition: all 0.2s;
  display: flex;
  align-items: center;
  justify-content: center;
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.12);
}

.swatch:hover {
  transform: scale(1.1);
}

.swatch.active {
  border-color: var(--color-primary);
}

.swatch svg {
  width: 16px;
  height: 16px;
  color: var(--color-primary);
}

/* Button groups */
.btn-group {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
}

.opt-btn {
  padding: 6px 16px;
  border-radius: 20px;
  font-size: var(--text-sm);
  font-weight: 500;
  border: 1px solid rgba(0, 0, 0, 0.12);
  background: transparent;
  color: inherit;
  cursor: pointer;
  transition: all 0.2s;
  white-space: nowrap;
}

.opt-btn:hover {
  border-color: var(--color-primary);
}

.opt-btn:disabled {
  cursor: not-allowed;
  opacity: 0.45;
}

.opt-btn.active {
  background: var(--color-primary);
  color: white;
  border-color: var(--color-primary);
}

/* Steppers */
.stepper {
  display: flex;
  align-items: center;
  border-radius: 20px;
  border: 1px solid rgba(0, 0, 0, 0.12);
  overflow: hidden;
}

.step-btn {
  padding: 6px 14px;
  font-size: var(--text-sm);
  font-weight: 600;
  color: inherit;
  background: transparent;
  cursor: pointer;
  transition: background 0.15s;
  border: none;
  min-width: 40px;
}

.step-btn:hover {
  background: rgba(0, 0, 0, 0.06);
}

.step-btn:active {
  background: rgba(0, 0, 0, 0.1);
}

.step-val {
  min-width: 50px;
  text-align: center;
  font-size: var(--text-base);
  font-variant-numeric: tabular-nums;
  border-left: 1px solid rgba(0, 0, 0, 0.08);
  border-right: 1px solid rgba(0, 0, 0, 0.08);
  padding: 6px 0;
}

@media (max-width: 420px) {
  .read-settings {
    padding: 16px;
  }

  .settings-header {
    align-items: center;
    gap: 8px;
  }

  .settings-title {
    font-size: var(--text-lg);
  }

  .reset-btn {
    padding: 6px 12px;
    font-size: var(--text-xs);
  }

  .setting-row {
    align-items: center;
    gap: 12px;
  }

  .setting-row label {
    min-width: 60px;
    font-size: var(--text-sm);
  }

  .btn-group {
    gap: 6px;
    flex: 0 1 auto;
  }

  .stepper,
  .voice-select,
  .theme-swatches {
    flex: 0 1 auto;
    min-width: 0;
    max-width: 100%;
  }

  .stepper {
    width: auto;
    display: inline-flex;
  }

  .opt-btn {
    padding: 6px 12px;
    font-size: var(--text-xs);
  }

  .step-btn {
    min-width: 36px;
    padding: 6px 10px;
  }

  .step-val {
    min-width: 42px;
    font-size: var(--text-sm);
  }

  .voice-select {
    width: auto;
  }

  .setting-hint {
    padding-left: 0;
    margin-top: -12px;
  }

  .server-speech-note {
    margin-left: 0;
  }
}
</style>
