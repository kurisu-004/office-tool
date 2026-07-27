<script setup lang="ts">
import { ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { ElMessage } from "element-plus";
import type { UploadProps, UploadUserFile } from "element-plus";

interface SheetData {
  name: string;
  headers: string[];
  rows: string[][];
}

interface XlsxData {
  sheets: SheetData[];
}

const fileList = ref<UploadUserFile[]>([]);
const fileName = ref("");
const sheets = ref<SheetData[]>([]);
const loading = ref(false);
const activeName = ref("");

const handleChange: UploadProps["onChange"] = (uploadFile) => {
  // auto-upload=false → no upload fires; just capture the latest selected file.
  // Replace fileList so only the most recent selection is kept.
  fileList.value = [uploadFile];
  fileName.value = uploadFile.name;
  sheets.value = [];
  activeName.value = "";
};

const handleRemove: UploadProps["onRemove"] = () => {
  fileList.value = [];
  fileName.value = "";
  sheets.value = [];
  activeName.value = "";
};

async function preview() {
  const raw = fileList.value[0]?.raw;
  if (!(raw instanceof File)) {
    ElMessage.warning("请先选择 xlsx 文件");
    return;
  }
  loading.value = true;
  try {
    const buffer = await raw.arrayBuffer();
    const bytes = Array.from(new Uint8Array(buffer));
    const data = await invoke<XlsxData>("read_xlsx", { bytes });
    sheets.value = data.sheets;
    activeName.value = data.sheets[0]?.name ?? "";
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e);
    ElMessage.error(`读取失败: ${msg}`);
  } finally {
    loading.value = false;
  }
}
</script>

<template>
  <div class="xlsx-preview">
    <div class="toolbar">
      <el-upload
        v-model:file-list="fileList"
        :auto-upload="false"
        :show-file-list="false"
        :on-change="handleChange"
        :on-remove="handleRemove"
        accept=".xlsx,.xlsm,.xlsb"
      >
        <el-button type="primary">浏览</el-button>
      </el-upload>
      <el-input
        v-model="fileName"
        readonly
        placeholder="未选择文件"
        class="filename-input"
      />
      <el-button type="success" :loading="loading" @click="preview">
        预览
      </el-button>
    </div>

    <el-empty
      v-if="!sheets.length"
      description="请选择并预览 xlsx 文件"
      class="empty-area"
    />

    <el-tabs
      v-else
      v-model="activeName"
      class="xlsx-tabs"
    >
      <el-tab-pane
        v-for="sheet in sheets"
        :key="sheet.name"
        :name="sheet.name"
        :label="sheet.name"
      >
        <el-table
          :data="sheet.rows"
          border
          stripe
          height="100%"
          style="width: 100%"
        >
          <el-table-column
            v-for="(h, i) in sheet.headers"
            :key="i"
            :label="h || `列${i + 1}`"
            show-overflow-tooltip
          >
            <template #default="{ row }">
              {{ row[i] ?? "" }}
            </template>
          </el-table-column>
        </el-table>
      </el-tab-pane>
    </el-tabs>
  </div>
</template>

<style scoped>
.xlsx-preview {
  display: flex;
  flex-direction: column;
  height: 100vh;
  padding: 16px;
  box-sizing: border-box;
}

.toolbar {
  display: flex;
  align-items: center;
  gap: 8px;
  flex: 0 0 auto;
}

.filename-input {
  flex: 1;
}

.empty-area {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
}

.xlsx-tabs {
  flex: 1;
  display: flex;
  flex-direction: column;
  margin-top: 16px;
  min-height: 0;
}

.xlsx-tabs :deep(.el-tab-pane) {
  flex: 1;
  display: flex;
  min-height: 0;
}

.xlsx-tabs :deep(.el-tab-pane > .el-table) {
  flex: 1;
}
</style>