import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const { invokeMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: invokeMock,
}))

import { openDownloadUrl } from './update'

const DOWNLOAD_URL = 'https://example.com/app.zip'

describe('openDownloadUrl', () => {
  let openSpy: ReturnType<typeof vi.spyOn>

  beforeEach(() => {
    vi.clearAllMocks()
    openSpy = vi.spyOn(window, 'open').mockImplementation(() => null)
    // setup.ts 默认注入 Tauri 标记；每个用例按环境覆盖。
    vi.stubGlobal('__TAURI_INTERNALS__', { invoke: vi.fn() })
  })

  afterEach(() => {
    vi.restoreAllMocks()
  })

  it('tauri 环境走 invoke(open_download_url)', async () => {
    await expect(openDownloadUrl(DOWNLOAD_URL)).resolves.toBe(true)

    expect(invokeMock).toHaveBeenCalledWith('open_download_url', { url: DOWNLOAD_URL })
    expect(openSpy).not.toHaveBeenCalled()
  })

  it('纯浏览器环境走 window.open 新标签页', async () => {
    vi.stubGlobal('__TAURI_INTERNALS__', undefined)

    await expect(openDownloadUrl(DOWNLOAD_URL)).resolves.toBe(true)

    expect(openSpy).toHaveBeenCalledWith(DOWNLOAD_URL, '_blank')
    expect(invokeMock).not.toHaveBeenCalled()
  })

  it('非 http/https url 不执行任何打开动作', async () => {
    await expect(openDownloadUrl('ftp://example.com/app.zip')).resolves.toBe(false)
    await expect(openDownloadUrl('javascript:alert(1)')).resolves.toBe(false)
    await expect(openDownloadUrl('')).resolves.toBe(false)

    expect(invokeMock).not.toHaveBeenCalled()
    expect(openSpy).not.toHaveBeenCalled()
  })
})
