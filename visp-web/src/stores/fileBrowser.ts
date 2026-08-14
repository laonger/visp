import { defineStore } from 'pinia'
import type { ProjectFileEntry } from '../api/types'

export const useFileBrowserStore = defineStore('fileBrowser', {
  state: () => ({
    previewFile: null as ProjectFileEntry | null,
  }),
  actions: {
    openPreview(file: ProjectFileEntry) {
      this.previewFile = file
    },
    closePreview() {
      this.previewFile = null
    },
  },
})
