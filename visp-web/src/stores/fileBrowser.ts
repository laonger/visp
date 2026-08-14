import { defineStore } from 'pinia'
import type { ProjectFileEntry } from '../api/types'
import { inferKind } from '../utils/projectPath'

export type FileBrowserView = 'sessions' | 'files' | 'todo'

export const useFileBrowserStore = defineStore('fileBrowser', {
  state: () => ({
    view: 'sessions' as FileBrowserView,
    pendingDir: null as string | null,
    previewFile: null as ProjectFileEntry | null,
  }),
  actions: {
    switchView(v: FileBrowserView) {
      this.view = v
    },
    openPath(relPath: string, name: string) {
      const dir = relPath.split('/').slice(0, -1).join('/')
      this.pendingDir = dir
      this.view = 'files'
      this.previewFile = { name, path: relPath, kind: inferKind(name) }
    },
    clearPendingDir() {
      this.pendingDir = null
    },
    openPreview(file: ProjectFileEntry) {
      this.previewFile = file
    },
    closePreview() {
      this.previewFile = null
    },
  },
})
