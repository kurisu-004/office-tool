import { createRouter, createWebHashHistory, type RouteRecordRaw } from "vue-router";
import type { Component } from "vue";
import ToolboxView from "../views/ToolboxView.vue";
import ToolView from "../views/ToolView.vue";
import { tools } from "../lib/tools";

declare module "vue-router" {
  interface RouteMeta {
    toolName?: string;
    toolComponent?: Component;
  }
}

const toolRoutes: RouteRecordRaw[] = tools.map((t) => ({
  path: t.route,
  name: `tool-${t.id}`,
  component: ToolView,
  meta: { toolName: t.name, toolComponent: t.component },
}));

export const router = createRouter({
  history: createWebHashHistory(),
  routes: [
    { path: "/", name: "toolbox", component: ToolboxView },
    ...toolRoutes,
    { path: "/:pathMatch(.*)*", redirect: "/" },
  ],
});

export default router;
