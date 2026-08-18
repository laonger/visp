import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'
import tailwindcss from '@tailwindcss/vite'

export default defineConfig({
  plugins: [vue(), tailwindcss()],
  server: {
    // 固定 5173 并 strictPort：tauri.conf.json 的 devUrl 写死 localhost:5173。
    // 若被其他进程占用而静默换端口，desktop 会连到错误的页面（"没有加载
    // visp-web"）。strictPort 让端口冲突时立即报错而不是悄悄换端口。
    port: 5173,
    strictPort: true,
    proxy: {
      '/api': {
        target: 'http://127.0.0.1:8080',
        ws: true,
      },
    },
  },
})
