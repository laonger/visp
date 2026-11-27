// 打开升级下载地址。
//
// 设计决策 2A：Tauri 环境走 `open_download_url` command（协议白名单在
// command 侧还会再校验一次）；纯浏览器环境退化为 `window.open`。
// 打开前在前端先做一次 http/https 校验，非法协议直接忽略。

export function isAllowedDownloadUrl(url: string): boolean {
  return typeof url === 'string' && /^https?:\/\//i.test(url)
}

export async function openDownloadUrl(url: string): Promise<boolean> {
  if (!isAllowedDownloadUrl(url)) return false

  if (typeof window !== 'undefined' && window.__TAURI_INTERNALS__) {
    const { invoke } = await import('@tauri-apps/api/core')
    await invoke('open_download_url', { url })
    return true
  }

  window.open(url, '_blank')
  return true
}
