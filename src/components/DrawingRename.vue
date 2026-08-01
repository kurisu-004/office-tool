<script setup lang="ts">
import { ref, computed } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { ElMessage } from "element-plus";

interface RenameMapping {
  rowIndex: number;
  sourceZip: string;
  sourceFilename: string;
  extension: string;
  materialNumber: string;
  goodsName: string;
  targetBasename: string;
  targetFilename: string;
  xlsxColumn: string;
}

interface DrawingPlan {
  xlsxFiles: string[];
  xlsxFile: string;
  sourceDir: string;
  zips: string[];
  mappings: RenameMapping[];
  warnings: string[];
  duplicateGroups: number;
}

type RenameStatus =
  | "renamed"
  | "missing_source"
  | "target_collision_resolved"
  | "error";

interface RenameRecord {
  rowIndex: number;
  sourceZip: string;
  sourceFilename: string;
  targetFilename: string;
  status: RenameStatus;
  message: string;
}

interface RenameReport {
  outputDir: string;
  total: number;
  renamed: number;
  missingSource: number;
  errors: number;
  records: RenameRecord[];
  globalError?: string;
}

const sourceDir = ref("");
const plan = ref<DrawingPlan | null>(null);
const report = ref<RenameReport | null>(null);
const planning = ref(false);
const executing = ref(false);
const removeSpaces = ref(true);
const xlsxCandidates = ref<string[]>([]);
const selectedXlsx = ref<string>("");

const canPlan = computed(() => sourceDir.value !== "" && !planning.value);
const canExecute = computed(
  () => plan.value !== null && !executing.value
);

async function pickDir() {
  try {
    const result = await openDialog({
      directory: true,
      multiple: false,
      title: "选择工作目录（含 xlsx 和 zip）",
    });
    if (typeof result === "string" && result !== "") {
      sourceDir.value = result;
      plan.value = null;
      report.value = null;
      await loadXlsxCandidates();
    }
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e);
    ElMessage.error(`打开目录选择器失败: ${msg}`);
  }
}

async function loadXlsxCandidates() {
  if (!sourceDir.value) {
    xlsxCandidates.value = [];
    selectedXlsx.value = "";
    return;
  }
  try {
    const list = await invoke<string[]>("list_xlsx_candidates", {
      sourceDir: sourceDir.value,
    });
    xlsxCandidates.value = list;
    if (list.length === 1) {
      selectedXlsx.value = list[0];
    } else if (list.length > 1 && !list.includes(selectedXlsx.value)) {
      selectedXlsx.value = list[0];
    } else if (list.length === 0) {
      selectedXlsx.value = "";
    }
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e);
    ElMessage.error(`读取目录失败: ${msg}`);
    xlsxCandidates.value = [];
    selectedXlsx.value = "";
  }
}

async function doPlan() {
  if (!sourceDir.value) {
    ElMessage.warning("请先选择工作目录");
    return;
  }
  planning.value = true;
  try {
    const p = await invoke<DrawingPlan>("plan_rename", {
      sourceDir: sourceDir.value,
      removeSpaces: removeSpaces.value,
      selectedXlsx: selectedXlsx.value || null,
    });
    plan.value = p;
    report.value = null;
    if (p.warnings.length > 0) {
      ElMessage.warning(
        `解析完成，共 ${p.mappings.length} 条映射，${p.warnings.length} 条提示`
      );
    } else {
      ElMessage.success(`解析完成，共 ${p.mappings.length} 条映射`);
    }
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e);
    ElMessage.error(`解析失败: ${msg}`);
  } finally {
    planning.value = false;
  }
}

async function doExecute() {
  if (!plan.value) {
    ElMessage.warning("请先解析目录");
    return;
  }
  executing.value = true;
  try {
    const r = await invoke<RenameReport>("execute_rename", {
      plan: plan.value,
    });
    report.value = r;
    const parts: string[] = [];
    if (r.renamed > 0) parts.push(`成功 ${r.renamed}`);
    if (r.missingSource > 0) parts.push(`缺失 ${r.missingSource}`);
    if (r.errors > 0) parts.push(`失败 ${r.errors}`);
    ElMessage.success(
      parts.length > 0 ? `完成：${parts.join(" / ")}` : `完成 ${r.total} 条`
    );
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e);
    ElMessage.error(`执行失败: ${msg}`);
  } finally {
    executing.value = false;
  }
}

const statusType = (s: RenameStatus) =>
  (
    {
      renamed: "success",
      missing_source: "warning",
      target_collision_resolved: "info",
      error: "danger",
    } as const
  )[s];

const statusLabel = (s: RenameStatus): string =>
  (
    {
      renamed: "已复制",
      missing_source: "源文件缺失",
      target_collision_resolved: "冲突已解决",
      error: "错误",
    } as const
  )[s];
</script>

<template>
  <div class="drawing-rename">
    <el-card shadow="never" class="card">
      <template #header>
        <span>1. 选择工作目录</span>
      </template>
      <div class="dir-row">
        <el-button type="primary" @click="pickDir">浏览目录</el-button>
        <el-input
          v-model="sourceDir"
          readonly
          placeholder="未选择目录"
          class="dir-input"
        />
        <el-button
          type="success"
          :loading="planning"
          :disabled="!canPlan"
          @click="doPlan"
        >
          解析
        </el-button>
      </div>
      <div class="option-row">
        <el-checkbox v-model="removeSpaces">
          移除目标文件名中的空格（默认勾选）
        </el-checkbox>
      </div>
      <div v-if="xlsxCandidates.length > 1" class="option-row">
        <span class="opt-label">选择 xlsx：</span>
        <el-select
          v-model="selectedXlsx"
          placeholder="请选择 xlsx"
          style="width: 320px"
        >
          <el-option
            v-for="f in xlsxCandidates"
            :key="f"
            :label="f"
            :value="f"
          />
        </el-select>
      </div>
      <template v-if="plan">
        <el-alert
          type="info"
          :closable="false"
          show-icon
          class="info-alert"
        >
          <template #title>
            <span>
              扫描到 {{ plan.xlsxFiles.length }} 个 xlsx（{{ plan.xlsxFile }}）和 {{ plan.zips.length }}
              个 zip（{{ plan.zips.join("、") }}）
            </span>
          </template>
        </el-alert>
      </template>
      <template v-if="plan && plan.warnings.length > 0">
        <el-alert
          v-for="(w, i) in plan.warnings"
          :key="i"
          :title="w"
          type="warning"
          :closable="false"
          show-icon
          class="warn-alert"
        />
      </template>
    </el-card>

    <el-card v-if="plan" shadow="never" class="card">
      <template #header>
        <span>
          2. 映射预览（{{ plan.mappings.length }} 条，去重 {{ plan.duplicateGroups }} 组）
        </span>
      </template>
      <el-table
        :data="plan.mappings"
        border
        stripe
        height="100%"
        style="width: 100%"
      >
        <el-table-column prop="rowIndex" label="行号" width="70" />
        <el-table-column prop="sourceZip" label="来源 zip" width="160" />
        <el-table-column prop="xlsxColumn" label="xlsx 列" width="130" />
        <el-table-column
          prop="materialNumber"
          label="物料编号"
          width="170"
          show-overflow-tooltip
        />
        <el-table-column
          prop="goodsName"
          label="货物名称"
          width="200"
          show-overflow-tooltip
        />
        <el-table-column
          prop="sourceFilename"
          label="原文件名"
          width="240"
          show-overflow-tooltip
        />
        <el-table-column
          prop="targetFilename"
          label="目标文件名"
          show-overflow-tooltip
        />
      </el-table>
    </el-card>

    <el-card shadow="never" class="card">
      <template #header>
        <span>3. 执行（解压 zip 并改名到 &lt;源目录&gt;/重命名/）</span>
      </template>
      <el-button
        type="primary"
        :loading="executing"
        :disabled="!canExecute"
        @click="doExecute"
      >
        开始执行
      </el-button>
      <template v-if="report">
        <el-alert
          :title="`输出目录：${report.outputDir}`"
          type="info"
          :closable="false"
          show-icon
          class="info-alert"
        />
        <el-alert
          v-if="report.globalError"
          :title="`全局提示：${report.globalError}`"
          type="warning"
          :closable="false"
          show-icon
          class="warn-alert"
        />
        <el-alert
          :title="`总计 ${report.total} | 成功 ${report.renamed} | 缺失 ${report.missingSource} | 失败 ${report.errors}`"
          :type="
            report.errors > 0
              ? 'warning'
              : report.missingSource > 0
              ? 'info'
              : 'success'
          "
          :closable="false"
          show-icon
          class="info-alert"
        />
        <el-table
          :data="report.records"
          border
          stripe
          height="100%"
          style="width: 100%"
        >
          <el-table-column prop="rowIndex" label="行号" width="70" />
          <el-table-column prop="sourceZip" label="来源 zip" width="160" />
          <el-table-column
            prop="sourceFilename"
            label="原文件名"
            width="240"
            show-overflow-tooltip
          />
          <el-table-column
            prop="targetFilename"
            label="目标文件名"
            width="240"
            show-overflow-tooltip
          />
          <el-table-column label="状态" width="140">
            <template #default="{ row }">
              <el-tag :type="statusType(row.status)" disable-transitions>
                {{ statusLabel(row.status) }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column
            prop="message"
            label="备注"
            show-overflow-tooltip
          />
        </el-table>
      </template>
    </el-card>
  </div>
</template>

<style scoped>
.drawing-rename {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 16px;
  height: 100%;
  box-sizing: border-box;
  overflow-y: auto;
}
.card {
  flex: 0 0 auto;
}
.dir-row {
  display: flex;
  gap: 8px;
  align-items: center;
}
.dir-input {
  flex: 1;
}
.option-row {
  margin-top: 12px;
}
.opt-label {
  margin-right: 8px;
}
.info-alert,
.warn-alert {
  margin-top: 12px;
}
</style>