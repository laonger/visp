import { createRouter, createWebHistory } from 'vue-router'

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

export default router
