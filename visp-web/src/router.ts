import { createRouter, createWebHistory } from 'vue-router'
import { useUpdateStore } from './stores/update'

const router = createRouter({
  history: createWebHistory(),
  routes: [
    {
      path: '/',
      name: 'home',
      redirect: '/sessions',
    },
    {
      path: '/sessions',
      name: 'sessions',
      component: () => import('./pages/SessionPage.vue'),
    },
    {
      path: '/sessions/:id',
      name: 'chat',
      component: () => import('./pages/SessionPage.vue'),
    },
  ],
})

// 强制更新时兜底拦截所有路由跳转（视觉遮罩之外的第二层逻辑防线）。
router.beforeEach(() => {
  return useUpdateStore().status !== 'required'
})

export default router
