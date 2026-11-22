// @vitest-environment jsdom
import { createApp, h, nextTick, type App } from 'vue'
import { afterEach, describe, expect, it, vi } from 'vitest'
import TtsCharacterList from './TtsCharacterList.vue'
import type { TtsCharacter, TtsCharacterPatch } from '../../api/tts'

let app: App | null = null
let host: HTMLDivElement | null = null

afterEach(() => {
  app?.unmount()
  app = null
  host?.remove()
  host = null
})

function makeCharacter(overrides: Partial<TtsCharacter> = {}): TtsCharacter {
  return {
    id: 'role_1',
    name: '米莉亚',
    aliases: ['小米'],
    gender: '女',
    age: '少女',
    personality: '活泼',
    voiceDescription: '清爽声线',
    performanceHints: [],
    evidenceConfidence: 'medium',
    descriptionVersion: 'voice_a',
    turns: 10,
    chapterCount: 2,
    first: 1,
    last: 3,
    sources: [{ index: 1, quote: '台词' }],
    locked: null,
    presetVoice: null,
    ...overrides,
  }
}

function mountList(characters: TtsCharacter[]) {
  const onUpdate = vi.fn()
  host = document.createElement('div')
  document.body.appendChild(host)
  app = createApp({
    setup() {
      return () =>
        h(TtsCharacterList, {
          characters,
          saving: false,
          onUpdate: (characterId: string, patch: TtsCharacterPatch) =>
            onUpdate(characterId, patch),
        })
    },
  })
  app.mount(host)
  return { root: host, onUpdate }
}

function expandFirst(root: HTMLElement) {
  const card = root.querySelector('.character-card') as HTMLButtonElement
  card.click()
}

function patchOf(onUpdate: ReturnType<typeof vi.fn>): TtsCharacterPatch {
  const [, patch] = onUpdate.mock.calls[0] as [string, TtsCharacterPatch]
  return patch
}

describe('TtsCharacterList 手动维护', () => {
  it('选择预设音色发出 presetVoice 补丁，未给出字段为 null', async () => {
    const { root, onUpdate } = mountList([makeCharacter()])
    expandFirst(root)
    await nextTick()

    const select = root.querySelector('.manual-controls select') as HTMLSelectElement
    select.value = '冰糖'
    select.dispatchEvent(new Event('change'))
    await nextTick()

    expect(onUpdate).toHaveBeenCalledTimes(1)
    const [characterId, patch] = onUpdate.mock.calls[0] as [string, TtsCharacterPatch]
    expect(characterId).toBe('role_1')
    expect(patch.presetVoice).toBe('冰糖')
    expect(patch.locked).toBeNull()
    expect(patch.voiceDescription).toBeNull()
  })

  it('清空选择回落按描述合成', async () => {
    const { root, onUpdate } = mountList([makeCharacter({ presetVoice: '茉莉' })])
    expandFirst(root)
    await nextTick()

    const select = root.querySelector('.manual-controls select') as HTMLSelectElement
    select.value = ''
    select.dispatchEvent(new Event('change'))
    await nextTick()

    expect(patchOf(onUpdate).presetVoice).toBe('')
  })

  it('锁定开关发出 locked 补丁；锁定角色显示标记', async () => {
    const { root, onUpdate } = mountList([makeCharacter({ locked: true })])
    expect(root.querySelector('.lock-mark')).toBeTruthy()

    expandFirst(root)
    await nextTick()
    const lock = root.querySelector('.lock-item input') as HTMLInputElement
    lock.checked = false
    lock.dispatchEvent(new Event('change'))
    await nextTick()

    expect(patchOf(onUpdate).locked).toBe(false)
  })

  it('编辑表单保存：描述/性别/年龄与切分去空后的别名', async () => {
    const { root, onUpdate } = mountList([makeCharacter()])
    expandFirst(root)
    await nextTick()

    const toggle = [...root.querySelectorAll('button')].find((item) =>
      item.textContent?.includes('编辑描述')
    ) as HTMLButtonElement
    toggle.click()
    await nextTick()

    const textarea = root.querySelector('.edit-area textarea') as HTMLTextAreaElement
    textarea.value = '  沉稳声线  '
    textarea.dispatchEvent(new Event('input'))
    const [gender, age, aliases] = [
      ...root.querySelectorAll('.edit-field input'),
    ] as HTMLInputElement[]
    for (const [field, value] of [
      [gender, '女'],
      [age, '成年'],
      [aliases, '小米、 米粒,雪酱；'],
    ] as const) {
      field.value = value
      field.dispatchEvent(new Event('input'))
    }

    const save = [...root.querySelectorAll('button')].find((item) =>
      item.textContent?.includes('保存修改')
    ) as HTMLButtonElement
    save.click()

    const patch = patchOf(onUpdate)
    expect(patch.voiceDescription).toBe('沉稳声线')
    expect(patch.gender).toBe('女')
    expect(patch.age).toBe('成年')
    expect(patch.aliases).toEqual(['小米', '米粒', '雪酱'])
    expect(patch.locked).toBeNull()
  })

  it('characters 更新后表单跟随最新数据复位', async () => {
    const characters = [makeCharacter()]
    const { root } = mountList(characters)
    expandFirst(root)
    await nextTick()

    const toggle = [...root.querySelectorAll('button')].find((item) =>
      item.textContent?.includes('编辑描述')
    ) as HTMLButtonElement
    toggle.click()
    await nextTick()
    const textarea = root.querySelector('.edit-area textarea') as HTMLTextAreaElement
    textarea.value = '临时草稿'

    characters[0] = makeCharacter({ voiceDescription: '服务端新描述', aliases: ['新别名'] })
    app?.unmount()
    host = document.createElement('div')
    document.body.appendChild(host)
    app = createApp({
      setup: () => () => h(TtsCharacterList, { characters, saving: false, onUpdate: () => {} }),
    })
    app.mount(host)
    expandFirst(host)
    await nextTick()

    const freshToggle = [...host.querySelectorAll('button')].find((item) =>
      item.textContent?.includes('编辑描述')
    ) as HTMLButtonElement
    freshToggle.click()
    await nextTick()
    const fresh = host.querySelector('.edit-area textarea') as HTMLTextAreaElement
    expect(fresh.value).toBe('服务端新描述')
  })
})
