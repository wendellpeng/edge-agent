import { createApp } from "vue";
import { createRouter, createWebHashHistory } from "vue-router";
import App from "./App.vue";
import Tools from "./views/Tools.vue";
import AccessConfig from "./views/AccessConfig.vue";
import Console from "./views/Console.vue";

const routes = [
  { path: "/", redirect: "/tools" },
  { path: "/tools", component: Tools },
  { path: "/access", component: AccessConfig },
  { path: "/console", component: Console },
];

const router = createRouter({
  history: createWebHashHistory(),
  routes,
});

createApp(App).use(router).mount("#app");
