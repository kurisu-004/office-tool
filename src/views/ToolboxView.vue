<script setup lang="ts">
import ToolboxGrid from "../components/ToolboxGrid.vue";
</script>

<template>
  <main class="toolbox">
    <header class="toolbox-header">
      <h1>工具箱</h1>
    </header>
    <ToolboxGrid />
  </main>
</template>

<style scoped>
.toolbox {
  min-height: 100vh;
  padding: 32px 24px;
  box-sizing: border-box;
}

.toolbox-header h1 {
  margin: 0 0 24px;
  font-size: 22px;
  font-weight: 600;
  color: var(--el-text-color-primary);
}
</style>
