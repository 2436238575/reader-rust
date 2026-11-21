import { beforeEach, describe, expect, it, vi, type Mock } from 'vitest'
import http from './http'
import { getTtsCast, getTtsChapter, startTtsCast, startTtsChapter } from './tts'
import { API_V1_BASE } from '../utils/appBase'

vi.mock('./http', () => ({
  default: { get: vi.fn(), post: vi.fn() },
}))

const getMock = http.get as unknown as Mock
const postMock = http.post as unknown as Mock

beforeEach(() => {
  getMock.mockReset()
  postMock.mockReset()
})

describe('multi-speaker TTS API', () => {
  it('读取角色表与章节 manifest，404 空状态收敛为 null', async () => {
    getMock.mockResolvedValue({ data: { characterCount: 2, characters: [] } })
    await getTtsCast('book_1')
    expect(getMock).toHaveBeenLastCalledWith('/books/book_1/tts/cast', { baseURL: API_V1_BASE })

    await getTtsChapter('book_1', 3)
    expect(getMock).toHaveBeenLastCalledWith('/books/book_1/tts/chapters/3', {
      baseURL: API_V1_BASE,
    })

    // 后端未生成的 404 code 是 NOT_FOUND（problem 通用码），同样收敛为 null；
    // 书不存在（BOOK_NOT_FOUND）等其余 404 照常抛出
    getMock.mockRejectedValue({ status: 404, code: 'NOT_FOUND' })
    await expect(getTtsCast('book_1')).resolves.toBeNull()
    await expect(getTtsChapter('book_1', 3)).resolves.toBeNull()
    getMock.mockRejectedValue({ status: 404, code: 'BOOK_NOT_FOUND' })
    await expect(getTtsCast('book_1')).rejects.toMatchObject({ status: 404 })
  })

  it('生成请求携带参数与幂等键', async () => {
    postMock.mockResolvedValue({ data: { id: 'tsk_1' } })
    await startTtsCast('book_1', { top: 20, minTurns: 4, refresh: true })
    expect(postMock).toHaveBeenLastCalledWith(
      '/books/book_1/tts/cast',
      { top: 20, minTurns: 4, refresh: true },
      { baseURL: API_V1_BASE, headers: { 'Idempotency-Key': expect.stringMatching(/^tts-cast-/) } }
    )

    await startTtsChapter('book_1', 2, true)
    expect(postMock).toHaveBeenLastCalledWith(
      '/books/book_1/tts/chapters/2',
      { refresh: true },
      {
        baseURL: API_V1_BASE,
        headers: { 'Idempotency-Key': expect.stringMatching(/^tts-chapter-/) },
      }
    )
  })
})
