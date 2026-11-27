import { defineStore } from 'pinia'
import { fetchClientVersion } from '../api/client'
import type { ClientVersionDto } from '../api/types'

export type UpdateStatus = 'idle' | 'checking' | 'available' | 'required'

function asNonEmptyString(value: unknown): string | null {
  return typeof value === 'string' && value.trim() !== '' ? value : null
}

export const useUpdateStore = defineStore('update', {
  state: () => ({
    status: 'idle' as UpdateStatus,
    version: null as string | null,
    downloadUrl: null as string | null,
    releaseNotes: null as string | null,
    forceUpdate: false,
  }),
  getters: {
    /// download_url 缺失时 UI 应禁用「立即更新」按钮（可选更新场景）。
    canOpenDownload: (state): boolean => state.downloadUrl !== null,
  },
  actions: {
    /// 检查线上最新版本。所有失败（网络/解析/无效响应）均静默回 idle，
    /// 绝不向外抛异常。
    async check(): Promise<void> {
      this.status = 'checking'
      try {
        const res: ClientVersionDto = await fetchClientVersion()
        this.applyResponse(res)
      } catch {
        this.reset()
      }
    },

    /// 仅可选更新（available）允许关闭；强制更新（required）忽略。
    dismiss(): void {
      if (this.status !== 'available') return
      this.reset()
    },

    reset(): void {
      this.status = 'idle'
      this.version = null
      this.downloadUrl = null
      this.releaseNotes = null
      this.forceUpdate = false
    },

    applyResponse(res: ClientVersionDto | null | undefined): void {
      if (!res || typeof res !== 'object') {
        this.reset()
        return
      }

      // 空态或无更新
      if (res.needs_update === false) {
        this.reset()
        return
      }

      const version = asNonEmptyString(res.version)
      if (!version) {
        this.reset()
        return
      }

      const downloadUrl = asNonEmptyString(res.download_url)
      const releaseNotes = asNonEmptyString(res.release_notes)

      if (res.force_update === true) {
        // 决策 C：强制更新要求 version 与 download_url 同时非空，
        // 否则视为无效响应，整体按空态处理。
        if (!downloadUrl) {
          this.reset()
          return
        }
        this.status = 'required'
        this.version = version
        this.downloadUrl = downloadUrl
        this.releaseNotes = releaseNotes
        this.forceUpdate = true
        return
      }

      // 可选更新：仅要求 version 非空，download_url 可为 null。
      this.status = 'available'
      this.version = version
      this.downloadUrl = downloadUrl
      this.releaseNotes = releaseNotes
      this.forceUpdate = false
    },
  },
})
