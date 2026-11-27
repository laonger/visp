import { createPinia, setActivePinia } from 'pinia'
import { useUpdateStore } from './update'

const { fetchClientVersionMock } = vi.hoisted(() => ({
  fetchClientVersionMock: vi.fn(),
}))

vi.mock('../api/client', () => ({
  fetchClientVersion: fetchClientVersionMock,
}))

function ok(data: unknown) {
  fetchClientVersionMock.mockResolvedValue(data)
}

describe('update store', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    fetchClientVersionMock.mockReset()
  })

  it('check_empty_state_idle: needs_update=false → idle', async () => {
    ok({
      version: null,
      download_url: null,
      release_notes: null,
      force_update: false,
      needs_update: false,
    })
    const store = useUpdateStore()
    await store.check()
    expect(store.status).toBe('idle')
    expect(store.version).toBeNull()
    expect(store.downloadUrl).toBeNull()
    expect(store.forceUpdate).toBe(false)
  })

  it('check_optional_update: force_update=false + version → available', async () => {
    ok({
      version: '0.7.0',
      download_url: 'https://example.com/app.zip',
      release_notes: 'Bug fixes',
      force_update: false,
      needs_update: true,
    })
    const store = useUpdateStore()
    await store.check()
    expect(store.status).toBe('available')
    expect(store.version).toBe('0.7.0')
    expect(store.downloadUrl).toBe('https://example.com/app.zip')
    expect(store.releaseNotes).toBe('Bug fixes')
    expect(store.forceUpdate).toBe(false)
    expect(store.canOpenDownload).toBe(true)
  })

  it('check_required_update: force_update=true + version + download_url → required', async () => {
    ok({
      version: '0.6.0',
      download_url: 'https://example.com/app.zip',
      release_notes: 'Critical security fix',
      force_update: true,
      needs_update: true,
    })
    const store = useUpdateStore()
    await store.check()
    expect(store.status).toBe('required')
    expect(store.version).toBe('0.6.0')
    expect(store.downloadUrl).toBe('https://example.com/app.zip')
    expect(store.forceUpdate).toBe(true)
  })

  it('required_missing_download_url_invalid: force_update=true + download_url=null → idle (决策 C)', async () => {
    ok({
      version: '0.6.0',
      download_url: null,
      release_notes: 'Critical',
      force_update: true,
      needs_update: true,
    })
    const store = useUpdateStore()
    await store.check()
    expect(store.status).toBe('idle')
    expect(store.version).toBeNull()
    expect(store.downloadUrl).toBeNull()
    expect(store.forceUpdate).toBe(false)
  })

  it('dismiss_only_optional: available → dismiss 回 idle；required → dismiss 无效', async () => {
    const store = useUpdateStore()

    ok({
      version: '0.7.0',
      download_url: 'https://example.com/app.zip',
      release_notes: null,
      force_update: false,
      needs_update: true,
    })
    await store.check()
    expect(store.status).toBe('available')
    store.dismiss()
    expect(store.status).toBe('idle')
    expect(store.version).toBeNull()

    ok({
      version: '0.8.0',
      download_url: 'https://example.com/app.zip',
      release_notes: 'Required',
      force_update: true,
      needs_update: true,
    })
    await store.check()
    expect(store.status).toBe('required')
    store.dismiss()
    expect(store.status).toBe('required')
    expect(store.version).toBe('0.8.0')
    expect(store.downloadUrl).toBe('https://example.com/app.zip')
  })

  it('check_network_error_silent: fetch 抛错 → idle，且 check() 不抛', async () => {
    fetchClientVersionMock.mockRejectedValue(new Error('network down'))
    const store = useUpdateStore()
    await expect(store.check()).resolves.toBeUndefined()
    expect(store.status).toBe('idle')
    expect(store.version).toBeNull()
    expect(store.downloadUrl).toBeNull()
  })

  it('check_malformed_response_silent: 无效 JSON 解析结果 → idle，不抛', async () => {
    fetchClientVersionMock.mockRejectedValue(new SyntaxError('Unexpected token'))
    const store = useUpdateStore()
    await expect(store.check()).resolves.toBeUndefined()
    expect(store.status).toBe('idle')
  })

  it('optional_missing_download_url_button_disabled: available + downloadUrl=null 状态可区分', async () => {
    ok({
      version: '0.7.1',
      download_url: null,
      release_notes: 'Notes',
      force_update: false,
      needs_update: true,
    })
    const store = useUpdateStore()
    await store.check()
    expect(store.status).toBe('available')
    expect(store.version).toBe('0.7.1')
    expect(store.downloadUrl).toBeNull()
    expect(store.canOpenDownload).toBe(false)
  })
})
