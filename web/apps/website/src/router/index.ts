import { createRouter, createWebHistory } from 'vue-router';
import { websiteMessages } from '@mp/web-locales/website';
import BlankLayout from '../layouts/BlankLayout.vue';
import AnnouncementsPage from '../views/AnnouncementsPage.vue';
import HomePage from '../views/HomePage.vue';
import SitePage from '../views/SitePage.vue';
import { publicPages } from './pages';

const defaultTitles = websiteMessages('zh-CN').route;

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
        ...publicPages.map(({ path, name }) => ({
          path,
          name,
          component: name === 'announcements' ? AnnouncementsPage : SitePage,
          meta: { title: defaultTitles[name], titleKey: name },
          props: name === 'announcements' ? undefined : { titleKey: name }
        })),
        {
          path: '404',
          name: '404',
          component: SitePage,
          meta: { title: defaultTitles['404'], titleKey: '404' },
          props: { titleKey: '404' }
        },
        {
          path: ':pathMatch(.*)*',
          component: SitePage,
          meta: { title: defaultTitles['404'], titleKey: '404' },
          props: { titleKey: '404' }
        }
      ]
    }
  ]
});
