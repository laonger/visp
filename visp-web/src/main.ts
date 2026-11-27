import { createApp } from 'vue'
import { createPinia } from 'pinia'
import { VueQueryPlugin } from '@tanstack/vue-query'
import App from './App.vue'
import router from './router'
import './index.css'
import { initServerUrl } from './api/config'
import { useUpdateStore } from './stores/update'

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown
  }
}

async function main(): Promise<void> {
  // Check if running inside Tauri
  if (window.__TAURI_INTERNALS__) {
    const { invoke } = await import('@tauri-apps/api/core')
    const serverUrl = await invoke<string>('get_server_url')
    initServerUrl(serverUrl)
  }

  const app = createApp(App)
  const pinia = createPinia()
  app.use(pinia)
  app.use(router)
  app.use(VueQueryPlugin)
  app.mount('#app')

  // 进入主界面后检查一次新版本；失败静默，绝不阻塞首屏。
  void useUpdateStore(pinia).check()
}

main()
