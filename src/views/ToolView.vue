<script setup lang="ts">
import { useRouter } from "vue-router";
import { ArrowLeft } from "@element-plus/icons-vue";

const router = useRouter();

function back() {
  void router.push("/");
}
</script>

<template>
  <div class="tool-shell">
    <header class="tool-bar">
      <span class="tool-title">{{ $route.meta.toolName ?? "工具" }}</span>
      <el-button text :icon="ArrowLeft" @click="back">返回</el-button>
    </header>
    <div class="tool-body">
      <component :is="$route.meta.toolComponent" />
    </div>
  </div>
</template>

<style scoped>
.tool-shell {
  display: flex;
  flex-direction: column;
  height: 100vh;
}

.tool-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 8px 16px;
  border-bottom: 1px solid var(--el-border-color-lighter);
  background: var(--el-fill-color-blank);
  flex: 0 0 auto;
}

.tool-title {
  font-size: 15px;
  font-weight: 600;
  color: var(--el-text-color-primary);
}

.tool-body {
  flex: 1 1 0;
  min-height: 0; /* critical: lets the flex child shrink below its content size */
  overflow: hidden;
  position: relative;
}

/* Override XlsxPreview's own height: 100vh so it fills the constrained body
   instead of overflowing. Source of XlsxPreview.vue is untouched. */
.tool-body :deep(.xlsx-preview) {
  height: 100%;
}
</style>
