import type { Component } from "vue";
import { Document } from "@element-plus/icons-vue";
import XlsxPreview from "../components/XlsxPreview.vue";

export interface ToolEntry {
  id: string;
  name: string;
  iconName: string;
  route: string;
  component: Component;
}

const ICON_MAP: Record<string, Component> = {
  Document,
};

export function resolveIcon(name: string): Component {
  const icon = ICON_MAP[name];
  if (!icon) throw new Error(`Unknown tool icon: ${name}`);
  return icon;
}

export const tools: readonly ToolEntry[] = Object.freeze([
  {
    id: "xlsx-preview",
    name: "XLSX 预览",
    iconName: "Document",
    route: "/tools/xlsx-preview",
    component: XlsxPreview,
  },
]);
