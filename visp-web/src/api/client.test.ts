import { afterEach, describe, expect, it, vi } from 'vitest'
import { fetchSessions, publishGame } from './client'
import type { PublishResult } from './types'

const sampleResult: PublishResult = {
  gameId: 'g-1',
  name: 'My Game',
  playUrl: 'http://localhost/play/g-1',
  zipUrl: 'http://localhost/zip/g-1.zip',
  createdAt: '2026-08-14T00:00:00Z',
}

function okResponse(json: unknown) {
  return {
    ok: true,
    status: 200,
    text: async () => '',
    json: async () => json,
  }
}

function errResponse(status: number, body: string) {
  return {
    ok: false,
    status,
    text: async () => body,
    json: async () => {
      throw new Error('no json body')
    },
  }
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('publishGame', () => {
  it('resolves with PublishResult on 200', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(okResponse(sampleResult)))

    await expect(publishGame('s1', 'My Game')).resolves.toEqual(sampleResult)
  })

  it('rejects with ApiError carrying status 422', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(errResponse(422, 'unprocessable')))

    await expect(publishGame('s1', 'My Game')).rejects.toMatchObject({
      name: 'ApiError',
      status: 422,
    })
  })

  it('rejects with ApiError carrying status 400 and the response body in message', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(errResponse(400, 'bad game name')))

    await expect(publishGame('s1', 'My Game')).rejects.toMatchObject({
      name: 'ApiError',
      status: 400,
      message: 'HTTP 400: bad game name',
    })
  })

  it('posts game_name and cover fields when coverFile is provided', async () => {
    const fetchMock = vi.fn().mockResolvedValue(okResponse(sampleResult))
    vi.stubGlobal('fetch', fetchMock)
    const cover = new File(['data'], 'cover.png', { type: 'image/png' })

    await publishGame('s1', 'My Game', cover)

    expect(fetchMock).toHaveBeenCalledTimes(1)
    const [url, init] = fetchMock.mock.calls[0]
    expect(url).toContain('/sessions/s1/publish')
    expect(init.method).toBe('POST')
    // No manual Content-Type: the browser sets multipart boundary itself
    expect(init.headers).toBeUndefined()
    const formData = init.body as FormData
    expect(formData.get('game_name')).toBe('My Game')
    expect(formData.get('cover')).toBe(cover)
  })

  it('sends only game_name when coverFile is omitted', async () => {
    const fetchMock = vi.fn().mockResolvedValue(okResponse(sampleResult))
    vi.stubGlobal('fetch', fetchMock)

    await publishGame('s1', 'My Game')

    const [, init] = fetchMock.mock.calls[0]
    const formData = init.body as FormData
    expect(formData.get('game_name')).toBe('My Game')
    expect(formData.get('cover')).toBeNull()
  })
})

describe('request regression', () => {
  it('still rejects with an Error instance on non-2xx', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(errResponse(500, 'boom')))

    await expect(fetchSessions()).rejects.toBeInstanceOf(Error)
  })
})
