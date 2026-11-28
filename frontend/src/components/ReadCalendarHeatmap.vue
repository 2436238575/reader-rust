<script setup lang="ts">
import { computed } from 'vue'
import {
  buildCalendarGrid,
  formatDayTooltip,
  formatReadingDuration,
  type CalendarCell,
} from '../utils/readCalendar'

const props = defineProps<{
  /** 区间起点 `YYYY-MM-DD`（服务器本地日历日，含） */
  startDay: string
  /** 区间终点（服务器今天，含） */
  endDay: string
  /** 区间内有阅读秒数的日子 */
  days: Array<{ day: string; seconds: number }>
}>()

const grid = computed(() => {
  const secondsByDay = new Map(props.days.map((d) => [d.day, d.seconds]))
  return buildCalendarGrid(props.startDay, props.endDay, secondsByDay)
})

function cellTitle(cell: CalendarCell) {
  return formatDayTooltip(cell.date, cell.seconds)
}
</script>

<template>
  <div class="heatmap">
    <div class="heatmap-scroll">
      <div class="heatmap-frame">
        <div
          class="heatmap-months"
          :style="{ gridTemplateColumns: `repeat(${grid.weeks.length}, 12px)` }"
        >
          <span
            v-for="label in grid.monthLabels"
            :key="label.column"
            class="heatmap-month"
            :style="{ gridColumnStart: label.column + 1 }"
          >
            {{ label.label }}
          </span>
        </div>
        <div class="heatmap-body">
          <div class="heatmap-weekdays" aria-hidden="true">
            <span class="heatmap-weekday"></span>
            <span class="heatmap-weekday">一</span>
            <span class="heatmap-weekday"></span>
            <span class="heatmap-weekday">三</span>
            <span class="heatmap-weekday"></span>
            <span class="heatmap-weekday">五</span>
            <span class="heatmap-weekday"></span>
          </div>
          <div class="heatmap-grid">
            <div v-for="(week, index) in grid.weeks" :key="index" class="heatmap-week">
              <span
                v-for="cell in week"
                :key="cell.date"
                class="heatmap-cell"
                :class="[`level-${cell.level}`, { future: cell.future }]"
                :title="cellTitle(cell)"
              ></span>
            </div>
          </div>
        </div>
      </div>
    </div>
    <div class="heatmap-footer">
      <span class="heatmap-total">
        近半年阅读 {{ formatReadingDuration(grid.totalSeconds) }}
      </span>
      <span class="heatmap-legend">
        少
        <span class="heatmap-cell level-0"></span>
        <span class="heatmap-cell level-1"></span>
        <span class="heatmap-cell level-2"></span>
        <span class="heatmap-cell level-3"></span>
        <span class="heatmap-cell level-4"></span>
        多
      </span>
    </div>
  </div>
</template>

<style scoped>
.heatmap {
  margin-top: 12px;
}

/* 抽屉在极窄屏（<360px）放不下 26 列：横向滚动兜底，不挤压格子 */
.heatmap-scroll {
  overflow-x: auto;
}

.heatmap-frame {
  /* 内容固定宽（格子不可收缩），这里只是撑起滚动容器 */
  width: fit-content;
}

/* 列距与 .heatmap-grid 的 gap 一致（12px 格 + 3px 列距），标签才能对准周列 */
.heatmap-months {
  display: grid;
  gap: 3px;
  margin-left: 20px;
  margin-bottom: 2px;
}

.heatmap-month {
  font-size: 11px;
  color: var(--color-text-secondary);
  white-space: nowrap;
}

.heatmap-body {
  display: flex;
  gap: 4px;
}

.heatmap-weekdays {
  display: grid;
  /* 行距与格子一致：12px 行 + 3px 行距 = 15px，「一/三/五」才能对准行 */
  grid-template-rows: repeat(7, 12px);
  gap: 3px;
  width: 16px;
  flex-shrink: 0;
}

.heatmap-weekday {
  font-size: 10px;
  line-height: 12px;
  color: var(--color-text-secondary);
}

.heatmap-grid {
  display: flex;
  gap: 3px;
}

/* 周列禁止 flex 收缩：抽屉放不下时走外层横向滚动，
   收缩会把 12px 格子挤成竖长条 */
.heatmap-week {
  display: grid;
  grid-template-rows: repeat(7, 12px);
  gap: 3px;
  flex-shrink: 0;
}

/* 单元格 12px、行列距各 3px（pitch 15px）：27 列约 425px，放不下时横向滚动 */
.heatmap-cell {
  width: 12px;
  height: 12px;
  border-radius: 2px;
  background-color: var(--color-bg-hover);
  display: inline-block;
}

.heatmap-cell.level-1 {
  background-color: rgba(var(--color-primary-rgb), 0.28);
}

.heatmap-cell.level-2 {
  background-color: rgba(var(--color-primary-rgb), 0.5);
}

.heatmap-cell.level-3 {
  background-color: rgba(var(--color-primary-rgb), 0.72);
}

.heatmap-cell.level-4 {
  background-color: var(--color-primary);
}

.heatmap-cell.future {
  visibility: hidden;
}

.heatmap-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  margin-top: 8px;
  font-size: 11px;
  color: var(--color-text-secondary);
}

.heatmap-legend {
  display: inline-flex;
  align-items: center;
  gap: 3px;
}

.heatmap-legend .heatmap-cell {
  width: 10px;
  height: 10px;
}
</style>
