<script setup lang="ts">
import { resolveIcon, tools } from "../lib/tools";
import { useRouter } from "vue-router";

const router = useRouter();
function open(route: string) {
  void router.push(route);
}
</script>

<template>
  <ul class="tool-grid">
    <li v-for="t in tools" :key="t.id" class="tool-cell">
      <button
        type="button"
        class="tool-button"
        :aria-label="t.name"
        @click="open(t.route)"
      >
        <el-icon :size="48" class="tool-icon">
          <component :is="resolveIcon(t.iconName)" />
        </el-icon>
        <span class="tool-label">{{ t.name }}</span>
      </button>
    </li>
  </ul>
</template>

<style scoped>
.tool-grid {
  list-style: none;
  margin: 0;
  padding: 0;
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(120px, 1fr));
  gap: 16px;
  max-width: 720px;
}

.tool-cell {
  display: flex;
}

.tool-button {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  padding: 16px 8px;
  background: var(--el-fill-color-blank);
  border: 1px solid var(--el-border-color-lighter);
  border-radius: 8px;
  cursor: pointer;
  color: var(--el-text-color-regular);
  transition:
    transform 0.12s ease,
    box-shadow 0.12s ease,
    border-color 0.12s ease;
}

.tool-button:hover {
  border-color: var(--el-color-primary);
  color: var(--el-color-primary);
  box-shadow: 0 2px 8px rgba(0, 0, 0, 0.06);
}

.tool-button:active {
  transform: scale(0.97);
}

.tool-icon {
  display: block;
}

.tool-label {
  font-size: 14px;
  line-height: 1.2;
}
</style>
