import { describe, expect, it } from 'vitest'
import {
  buildCalendarGrid,
  formatDayTooltip,
  formatReadingDuration,
  parseDay,
  readingLevel,
} from './readCalendar'

describe('readingLevel', () => {
  it('按 15 分钟 / 30 分钟 / 1 小时 / 2 小时分五档', () => {
    expect(readingLevel(0)).toBe(0)
    expect(readingLevel(60)).toBe(0)
    expect(readingLevel(15 * 60)).toBe(1)
    expect(readingLevel(30 * 60)).toBe(2)
    expect(readingLevel(60 * 60)).toBe(3)
    expect(readingLevel(120 * 60)).toBe(4)
    expect(readingLevel(10 * 3600)).toBe(4)
  })
})

describe('formatReadingDuration', () => {
  it('与统计卡片同口径', () => {
    expect(formatReadingDuration(0)).toBe('0分钟')
    expect(formatReadingDuration(45)).toBe('45秒')
    expect(formatReadingDuration(20 * 60)).toBe('20分钟')
    expect(formatReadingDuration(3600 + 5 * 60)).toBe('1小时5分钟')
  })
})

describe('formatDayTooltip', () => {
  it('有阅读带时长，无阅读标「无阅读」', () => {
    expect(formatDayTooltip('2026-11-29', 3900)).toBe('2026年11月29日：1小时5分钟')
    expect(formatDayTooltip('2026-11-29', 0)).toBe('2026年11月29日：无阅读')
  })
})

describe('buildCalendarGrid', () => {
  it('首列向前往齐到周日，尾列补齐到周六', () => {
    // 2026-11-29 是周日：无需前置；区间恰好 7 天 → 1 列
    const grid = buildCalendarGrid('2026-11-29', '2026-12-05', new Map())
    expect(grid.weeks.length).toBe(1)
    expect(grid.weeks[0].length).toBe(7)
    expect(grid.weeks[0][0].date).toBe('2026-11-29')
    expect(grid.weeks[0][6].date).toBe('2026-12-05')
    // 全列在区间内，没有 future 占位
    expect(grid.weeks[0].every((cell) => !cell.future)).toBe(true)
  })

  it('startDay 是周中时补前置空格子，区间外不计秒数', () => {
    // 2026-11-04 是周三（getUTCDay=3）：前置周日 11-01
    const seconds = new Map([['2026-11-04', 1200]])
    const grid = buildCalendarGrid('2026-11-04', '2026-11-04', seconds)
    expect(grid.weeks.length).toBe(1)
    expect(grid.weeks[0][0].date).toBe('2026-11-01')
    expect(grid.weeks[0][0].seconds).toBe(0)
    expect(grid.weeks[0][0].level).toBe(0)
    expect(grid.weeks[0][3].date).toBe('2026-11-04')
    expect(grid.weeks[0][3].level).toBe(1)
    // 尾部 12-05..12-06... 周六补位为 future
    const tail = grid.weeks[0].filter((cell) => cell.future)
    expect(tail.every((cell) => cell.level === 0)).toBe(true)
    expect(grid.totalSeconds).toBe(1200)
    expect(grid.activeDays).toBe(1)
  })

  it('endDay 之后的格子标 future（隐藏占位）', () => {
    // 2026-11-29 周日为今天：本周 11-30..12-05 是未来
    const grid = buildCalendarGrid('2026-11-29', '2026-11-29', new Map())
    const future = grid.weeks[0].filter((cell) => cell.future)
    expect(future.map((cell) => cell.date)).toEqual([
      '2026-11-30',
      '2026-12-01',
      '2026-12-02',
      '2026-12-03',
      '2026-12-04',
      '2026-12-05',
    ])
  })

  it('月份标签落在包含 1 号的周列上，且跨列相邻月份不重复', () => {
    // 2026-11-01（周日）到 2026-12-12（周六），恰好 6 周
    const grid = buildCalendarGrid('2026-11-01', '2026-12-12', new Map())
    expect(grid.weeks.length).toBe(6)
    expect(grid.monthLabels).toEqual([
      { column: 0, label: '11月' },
      { column: 4, label: '12月' },
    ])
  })

  it('列首属于上个月时，标签取该列 1 号所在月', () => {
    // 2026-10-28（周三）开档：首列 10-25(周日)..10-31 含不到 1 号；
    // 第二列 11-01..11-07 含 11-01 → 标 11月
    const grid = buildCalendarGrid('2026-10-28', '2026-11-07', new Map())
    expect(grid.weeks[0][0].date).toBe('2026-10-25')
    expect(grid.monthLabels).toEqual([{ column: 1, label: '11月' }])
  })

  it('parseDay 按纯日期展开（不受本地时区影响）', () => {
    expect(parseDay('2026-01-01').toISOString()).toBe('2026-01-01T00:00:00.000Z')
    expect(parseDay('2026-03-01').getUTCDay()).toBe(0) // 2026-03-01 是周日
  })
})
