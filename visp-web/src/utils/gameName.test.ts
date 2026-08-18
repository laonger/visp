import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import {
  extractTitleFromMarkdown,
  extractTopicFromDesignFilename,
  inferGameName,
  refineGameNameFromPrompt,
} from './gameName'

const { fetchProjectFilesMock } = vi.hoisted(() => ({
  fetchProjectFilesMock: vi.fn(),
}))

vi.mock('../api/client', () => ({
  fetchProjectFiles: fetchProjectFilesMock,
}))

const designResult = (names: string[]) => ({
  current: 'docs/design',
  parent: '',
  entries: names.map((name) => ({ name, path: `docs/design/${name}`, kind: 'text' as const })),
})

const emptyResult = { current: '', parent: '', entries: [] }

const docsDir = { name: 'docs', path: 'docs', kind: 'dir' as const }
const todoFile = { name: 'TODO.md', path: 'TODO.md', kind: 'text' as const }
const rootResult = (entries: Array<typeof docsDir | typeof todoFile>) => ({
  current: '',
  parent: '',
  entries,
})
const todoResult = (content: string) => ({
  current: 'TODO.md',
  parent: '',
  entries: [],
  content,
})

describe('extractTopicFromDesignFilename', () => {
  it('YYYY-MM-DD-<topic>-design.md → topic', () => {
    expect(extractTopicFromDesignFilename('2026-08-15-pong-design.md')).toBe('pong')
  })

  it('topic 可含连字符', () => {
    expect(extractTopicFromDesignFilename('2026-08-15-2d-platformer-game-design.md')).toBe(
      '2d-platformer-game',
    )
  })

  it('不匹配 → null', () => {
    expect(extractTopicFromDesignFilename('README.md')).toBeNull()
  })
})

describe('extractTitleFromMarkdown', () => {
  it('取首个 # 标题行（trim）', () => {
    expect(extractTitleFromMarkdown('# Pong 游戏\n\nbody text')).toBe('Pong 游戏')
  })

  it('无标题 → null', () => {
    expect(extractTitleFromMarkdown('no heading')).toBeNull()
  })
})

describe('refineGameNameFromPrompt', () => {
  it('去掉引导词，保留核心片段', () => {
    expect(refineGameNameFromPrompt('帮我做一个打砖块游戏')).toContain('打砖块')
  })

  it('空输入返回空串', () => {
    expect(refineGameNameFromPrompt('')).toBe('')
  })
})

describe('inferGameName', () => {
  beforeEach(() => {
    fetchProjectFilesMock.mockReset()
  })

  afterEach(() => {
    vi.restoreAllMocks()
  })

  it('有 design 文件 → 用文件名 topic', async () => {
    // 第一次调用 = 列根目录（含 docs），第二次 = docs/design
    fetchProjectFilesMock
      .mockResolvedValueOnce(rootResult([docsDir]))
      .mockResolvedValueOnce(designResult(['2026-08-15-pong-design.md']))
    expect(await inferGameName('s1', '/p/game', '帮我做一个打砖块游戏')).toBe('pong')
  })

  it('多个 design 文件 → 取最新日期（文件名降序）', async () => {
    fetchProjectFilesMock
      .mockResolvedValueOnce(rootResult([docsDir]))
      .mockResolvedValueOnce(
        designResult(['2026-08-14-flappy-design.md', '2026-08-15-pong-design.md']),
      )
    expect(await inferGameName('s1', '/p/game', '')).toBe('pong')
  })

  it('无 design（根无 docs）→ TODO.md 标题', async () => {
    fetchProjectFilesMock
      .mockResolvedValueOnce(rootResult([todoFile]))
      .mockResolvedValueOnce(todoResult('# Pong 游戏\n\nbuild a pong game'))
    expect(await inferGameName('s1', '/p/game', '')).toBe('Pong 游戏')
  })

  it('design 文件 topic 无意义 → 下一级 TODO.md 标题', async () => {
    fetchProjectFilesMock
      .mockResolvedValueOnce(rootResult([docsDir, todoFile]))
      .mockResolvedValueOnce(designResult(['2026-08-15-design.md']))
      .mockResolvedValueOnce(todoResult('# Flappy Bird\n\n'))
    expect(await inferGameName('s1', '/p/game', '')).toBe('Flappy Bird')
  })

  it('无 design 且无 TODO → 用户消息提炼', async () => {
    fetchProjectFilesMock.mockResolvedValueOnce(emptyResult)
    expect(await inferGameName('s1', '/p/game', '帮我做一个打砖块游戏')).toContain('打砖块')
  })

  it('全无 → project_path basename', async () => {
    fetchProjectFilesMock.mockResolvedValueOnce(emptyResult)
    expect(await inferGameName('s1', '/Users/me/games/my-game', '')).toBe('my-game')
  })

  it('fetchProjectFiles 抛错 → 逐级回退到 basename', async () => {
    fetchProjectFilesMock.mockRejectedValue(new Error('network down'))
    expect(await inferGameName('s1', '/p/game', '')).toBe('game')
  })
})
