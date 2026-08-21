/**
 * 构造游戏预览 iframe 的 URL。
 * 按 `/` 拆分后对每段 encodeURIComponent，再以 `/` 拼接，
 * 保留斜杠作为路径分隔符（避免 `test/test.html` 被编码成 `test%2Ftest.html`）。
 */
export function buildPreviewUrl(
  base: string,
  sessionId: string,
  file: string,
  iframeKey: number,
): string {
  const encoded = file.split('/').map(encodeURIComponent).join('/')
  return `${base}/sessions/${sessionId}/preview/${encoded}?_=${iframeKey}`
}