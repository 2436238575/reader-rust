import http from './http'
import type { components } from './generated'
import { API_V1_BASE, withAppBase } from '../utils/appBase'
import type { ApiTask } from './tasks'

export type TtsCast = components['schemas']['TtsCastManifest']
export type TtsCharacter = components['schemas']['TtsCharacter']
export type TtsChapter = components['schemas']['TtsChapterManifest']
export type TtsCastOptions = components['schemas']['TtsCastRequest']
export type TtsCharacterPatch = components['schemas']['TtsCharacterPatch']

/** TTS 资源本体不存在（未生成）→ 调用方按 null 处理；书不存在等其他 404 照常抛出。 */
function isTtsMissing(error: unknown) {
  const problem = error as { status?: number; code?: string } | null
  return (
    problem?.status === 404 && (problem.code === 'NOT_FOUND' || problem.code === 'TTS_NOT_FOUND')
  )
}

function idempotencyKey(kind: 'cast' | 'chapter') {
  const suffix =
    globalThis.crypto?.randomUUID?.() ?? `${Date.now()}-${Math.random().toString(36).slice(2)}`
  return `tts-${kind}-${suffix}`
}

export function getTtsCast(bookId: string): Promise<TtsCast | null> {
  return http
    .get<TtsCast>(`/books/${bookId}/tts/cast`, { baseURL: API_V1_BASE })
    .then((response) => response.data)
    .catch((error: unknown) => {
      if (isTtsMissing(error)) return null
      throw error
    })
}

export function startTtsCast(bookId: string, options: TtsCastOptions): Promise<ApiTask> {
  return http
    .post<ApiTask>(`/books/${bookId}/tts/cast`, options, {
      baseURL: API_V1_BASE,
      headers: { 'Idempotency-Key': idempotencyKey('cast') },
    })
    .then((response) => response.data)
}

export function getTtsChapter(bookId: string, chapterIndex: number): Promise<TtsChapter | null> {
  return http
    .get<TtsChapter>(`/books/${bookId}/tts/chapters/${chapterIndex}`, { baseURL: API_V1_BASE })
    .then((response) => response.data)
    .catch((error: unknown) => {
      if (isTtsMissing(error)) return null
      throw error
    })
}

export function startTtsChapter(
  bookId: string,
  chapterIndex: number,
  refresh = false
): Promise<ApiTask> {
  return http
    .post<ApiTask>(
      `/books/${bookId}/tts/chapters/${chapterIndex}`,
      { refresh },
      {
        baseURL: API_V1_BASE,
        headers: { 'Idempotency-Key': idempotencyKey('chapter') },
      }
    )
    .then((response) => response.data)
}

export function ttsAudioUrl(path: string) {
  return withAppBase(path)
}

/** 手动编辑角色表单个角色（描述/别名/预设音色/锁定）；返回更新后的完整角色表。 */
export function updateTtsCharacter(
  bookId: string,
  characterId: string,
  patch: TtsCharacterPatch
): Promise<TtsCast> {
  return http
    .patch<TtsCast>(`/books/${bookId}/tts/cast/characters/${characterId}`, patch, {
      baseURL: API_V1_BASE,
    })
    .then((response) => response.data)
}
