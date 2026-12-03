import { createApp } from 'vue';
import { RouterView } from 'vue-router';
import { router } from './router';
import { loadWebsiteLocales } from './locale';
import './style.css';

const app = createApp(RouterView);
app.use(router);
app.mount('#app');

void loadWebsiteLocales();
