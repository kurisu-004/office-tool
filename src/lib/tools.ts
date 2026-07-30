import type { Component } from "vue";
import { Document, Picture, User } from "@element-plus/icons-vue";
import XlsxPreview from "../components/XlsxPreview.vue";
import DrawingRename from "../components/DrawingRename.vue";
import AliasMapping from "../components/AliasMapping.vue";

export interface ToolEntry {
  id: string;
  name: string;
  iconName: string;
  route: string;
  component: Component;
}

const ICON_MAP: Record<string, Component> = {
  Document,
  Picture,
  User,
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
  {
    id: "drawing-rename",
    name: "图纸改名",
    iconName: "Picture",
    route: "/tools/drawing-rename",
    component: DrawingRename,
  },
  {
    id: "alias-mapping",
    name: "马甲映射",
    iconName: "User",
    route: "/tools/alias-mapping",
    component: AliasMapping,
  },
]);
