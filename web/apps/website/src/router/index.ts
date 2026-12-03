import { createRouter, createWebHistory } from 'vue-router';
import BlankLayout from '../layouts/BlankLayout.vue';
import HomePage from '../views/HomePage.vue';
import SitePage from '../views/SitePage.vue';
import { publicPages } from './pages';

const notFoundTitle = '页面不存在';

/** Registers public routes locally for both in-app navigation and direct links. */
export const router = createRouter({
  history: createWebHistory(import.meta.env.BASE_URL),
  routes: [
    {
      path: '/',
      component: BlankLayout,
      meta: { constant: true },
      children: [
        { path: '', name: 'home', component: HomePage },
        ...publicPages.map(({ path, name, title }) => ({
          path,
          name,
          component: SitePage,
          meta: { title },
          props: { title }
        })),
        {
          path: '404',
          name: '404',
          component: SitePage,
          meta: { title: notFoundTitle },
          props: { title: notFoundTitle }
        },
        {
          path: ':pathMatch(.*)*',
          component: SitePage,
          meta: { title: notFoundTitle },
          props: { title: notFoundTitle }
        }
      ]
    }
  ]
});

router.afterEach(({ meta }) => {
  const siteTitle = import.meta.env.VITE_APP_TITLE;
  document.title = typeof meta.title === 'string' ? `${meta.title} · ${siteTitle}` : siteTitle;
});
