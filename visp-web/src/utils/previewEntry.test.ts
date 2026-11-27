import { describe, expect, it, vi } from 'vitest'

import { encodePreviewPath, resolvePreviewEntry } from './previewEntry'

describe('resolvePreviewEntry', () => {
  it('uses index.html from the session root', async () => {
    const fetchProjectFilesMock = vi.fn()
    fetchProjectFilesMock.mockResolvedValue({
      current: '',
      parent: '',
      entries: [{ name: 'index.html', path: 'index.html', kind: 'text' }],
    })

    await expect(resolvePreviewEntry('s1', fetchProjectFilesMock)).resolves.toBe('index.html')
    expect(fetchProjectFilesMock).toHaveBeenCalledTimes(1)
  })

  it('finds an index.html inside a game subdirectory', async () => {
    const fetchProjectFilesMock = vi.fn()
    fetchProjectFilesMock.mockImplementation((_sessionId: string, path?: string) => {
      if (!path) {
        return Promise.resolve({
          current: '',
          parent: '',
          entries: [
            { name: 'other', path: 'other', kind: 'dir' },
            { name: 'jump-jump', path: 'jump-jump', kind: 'dir' },
          ],
        })
      }
      if (path === 'jump-jump') {
        return Promise.resolve({
          current: path,
          parent: '',
          entries: [
            { name: 'index.html', path: 'jump-jump\\index.html', kind: 'text' },
            { name: 'TODO.md', path: 'jump-jump\\TODO.md', kind: 'text' },
          ],
        })
      }
      return Promise.resolve({ current: path, parent: '', entries: [] })
    })

    await expect(resolvePreviewEntry('s1', fetchProjectFilesMock)).resolves.toBe('jump-jump/index.html')
  })

  it('falls back to the root entry when browsing fails', async () => {
    const fetchProjectFilesMock = vi.fn()
    fetchProjectFilesMock.mockRejectedValue(new Error('offline'))
    await expect(resolvePreviewEntry('s1', fetchProjectFilesMock)).resolves.toBe('index.html')
  })
})

describe('encodePreviewPath', () => {
  it('normalizes Windows separators and encodes every path segment', () => {
    expect(encodePreviewPath('小游戏\\index.html')).toBe('%E5%B0%8F%E6%B8%B8%E6%88%8F/index.html')
  })
})
