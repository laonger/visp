import { createPinia, setActivePinia } from 'pinia'
import { useFileBrowserStore } from './fileBrowser'

describe('fileBrowser store view + openPath', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  it('初始 view 为 sessions，pendingDir 为 null', () => {
    const store = useFileBrowserStore()
    expect(store.view).toBe('sessions')
    expect(store.pendingDir).toBeNull()
  })

  it('switchView("files") 后 view 更新为 files', () => {
    const store = useFileBrowserStore()
    store.switchView('files')
    expect(store.view).toBe('files')
  })

  it('switchView("todo") 后 view 更新为 todo', () => {
    const store = useFileBrowserStore()
    store.switchView('todo')
    expect(store.view).toBe('todo')
  })

  it('openPath("src/main.js", "main.js") 切换 view、设置 pendingDir 与预览', () => {
    const store = useFileBrowserStore()
    store.openPath('src/main.js', 'main.js')
    expect(store.view).toBe('files')
    expect(store.pendingDir).toBe('src')
    expect(store.previewFile).toEqual({ path: 'src/main.js', name: 'main.js', kind: 'text' })
  })

  it('openPath 根目录文件时 pendingDir 为空字符串', () => {
    const store = useFileBrowserStore()
    store.openPath('main.js', 'main.js')
    expect(store.pendingDir).toBe('')
  })

  it('openPath("a/b/c.md", "c.md") 的 pendingDir 为 a/b 且 kind 用 inferKind', () => {
    const store = useFileBrowserStore()
    store.openPath('a/b/c.md', 'c.md')
    expect(store.pendingDir).toBe('a/b')
    expect(store.previewFile?.kind).toBe('text')
  })

  it('closePreview 清空 previewFile 但 view 不变', () => {
    const store = useFileBrowserStore()
    store.openPath('src/main.js', 'main.js')
    store.closePreview()
    expect(store.previewFile).toBeNull()
    expect(store.view).toBe('files')
  })

  it('openPath("logo.png", "logo.png") 的 kind 为 image（inferKind）', () => {
    const store = useFileBrowserStore()
    store.openPath('logo.png', 'logo.png')
    expect(store.previewFile?.kind).toBe('image')
  })

  it('clearPendingDir 后 pendingDir 为 null', () => {
    const store = useFileBrowserStore()
    store.openPath('src/main.js', 'main.js')
    store.clearPendingDir()
    expect(store.pendingDir).toBeNull()
  })
})
