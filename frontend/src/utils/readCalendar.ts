// 日历热力图（GitHub 贡献图口径）的纯计算：色阶、周列展开、月份标签、悬浮文案。
// 服务端口径：`startDay..=endDay` 是服务器本地日历日（与「今日阅读/连续阅读」同一时区）。

/** 色阶阈值（秒）：≥15 分钟 / ≥30 分钟 / ≥1 小时 / ≥2 小时 */
const LEVEL_THRESHOLDS = [15 * 60, 30 * 60, 60 * 60, 120 * 60]

/** 时长文案：与统计卡片同口径（「X小时Y分钟」，不足 1 分钟显示秒）。 */
export function formatReadingDuration(seconds: number) {
  const safe = Math.max(0, Math.floor(seconds))
  if (safe <= 0) return '0分钟'
  const totalMinutes = Math.floor(safe / 60)
  if (totalMinutes < 1) return `${safe}秒`
  const hours = Math.floor(totalMinutes / 60)
  const minutes = totalMinutes % 60
  return hours ? `${hours}小时${minutes}分钟` : `${minutes}分钟`
}

export interface CalendarCell {
  /** `YYYY-MM-DD` */
  date: string
  /** 该日阅读秒数（区间外/未来为 0） */
  seconds: number
  /** 色阶 0..=4；0 = 无阅读 */
  level: number
  /** 服务器今天之后（本周尾部空位），渲染成透明占位 */
  future: boolean
}

export interface CalendarMonthLabel {
  /** 周列下标 */
  column: number
  /** 月份文案，如「6月」 */
  label: string
}

export interface CalendarGrid {
  /** 每列一周；行 0 = 周日 … 行 6 = 周六（GitHub 口径） */
  weeks: CalendarCell[][]
  monthLabels: CalendarMonthLabel[]
  /** 区间内阅读秒数合计 */
  totalSeconds: number
  /** 区间内有阅读的天数 */
  activeDays: number
}

export function readingLevel(seconds: number): number {
  let level = 0
  for (let i = 0; i < LEVEL_THRESHOLDS.length; i++) {
    if (seconds >= LEVEL_THRESHOLDS[i]) level = i + 1
  }
  return level
}

/** `YYYY-MM-DD` → UTC 0 点的 Date（日期运算不落本地时区） */
export function parseDay(day: string): Date {
  return new Date(`${day}T00:00:00Z`)
}

function addDays(date: Date, days: number): Date {
  return new Date(date.getTime() + days * 86_400_000)
}

function formatCell(date: Date): string {
  return date.toISOString().slice(0, 10)
}

/** 悬浮提示：「2026年11月29日：1小时20分钟」/「2026年11月29日：无阅读」 */
export function formatDayTooltip(date: string, seconds: number): string {
  const parsed = parseDay(date)
  const label = `${parsed.getUTCFullYear()}年${parsed.getUTCMonth() + 1}月${parsed.getUTCDate()}日`
  return seconds > 0 ? `${label}：${formatReadingDuration(seconds)}` : `${label}：无阅读`
}

/**
 * 从 `startDay..=endDay`（含两端）展开 GitHub 式周列网格。
 *
 * 首列向前往齐到周日（前置格子无数据，与 GitHub 一致渲染成空阶）；
 * 末列向后补齐到周六，超出 `endDay`（服务器今天）的格子标 `future`。
 * 月份标签落在「包含某月 1 号」的周列上。
 */
export function buildCalendarGrid(
  startDay: string,
  endDay: string,
  secondsByDay: Map<string, number>
): CalendarGrid {
  const start = parseDay(startDay)
  const end = parseDay(endDay)
  const leadDays = start.getUTCDay() // 0 = 周日
  const gridStart = addDays(start, -leadDays)
  const dayCount = Math.round((end.getTime() - start.getTime()) / 86_400_000) + 1
  const cellCount = leadDays + dayCount
  const columnCount = Math.ceil(cellCount / 7)

  const weeks: CalendarCell[][] = []
  const monthLabels: CalendarMonthLabel[] = []
  let lastLabelText = ''
  let totalSeconds = 0
  let activeDays = 0

  for (let column = 0; column < columnCount; column++) {
    const week: CalendarCell[] = []
    // 该列若包含某月 1 号，标签取那个月（列首可能还属于上个月）
    let monthStartLabel = ''
    for (let row = 0; row < 7; row++) {
      const date = addDays(gridStart, column * 7 + row)
      const dateText = formatCell(date)
      const future = date.getTime() > end.getTime()
      const inRange = !future && date.getTime() >= start.getTime()
      const seconds = inRange ? (secondsByDay.get(dateText) ?? 0) : 0
      if (inRange && seconds > 0) {
        totalSeconds += seconds
        activeDays += 1
      }
      if (inRange && date.getUTCDate() === 1) {
        monthStartLabel = `${date.getUTCMonth() + 1}月`
      }
      week.push({
        date: dateText,
        seconds,
        level: future ? 0 : readingLevel(seconds),
        future,
      })
    }
    weeks.push(week)
    // 同一个月份只标一次（月首列紧邻时不会重复挂标签）
    if (monthStartLabel && monthStartLabel !== lastLabelText) {
      monthLabels.push({ column, label: monthStartLabel })
      lastLabelText = monthStartLabel
    }
  }
  return { weeks, monthLabels, totalSeconds, activeDays }
}
