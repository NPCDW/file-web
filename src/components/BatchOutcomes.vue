<script setup lang="ts">
import { batchSummary } from '../workspaceBatch'
import type { BatchOutcome } from '../workspaceBatch'

defineProps<{ outcomes: readonly BatchOutcome[]; target?: string }>()
const labels: Record<BatchOutcome['state'], string> = {
  succeeded: '成功', failed: '失败', unknown: '结果不明', published: '已发布但有异常', partial: '部分完成', skipped: '未执行',
}
</script>

<template>
  <p class="notice notice-info" role="status">{{ batchSummary(outcomes) }}。</p>
  <p v-if="target !== undefined" class="transfer-path">目标目录：<code>/{{ target }}</code></p>
  <ul class="batch-entries" aria-label="逐项操作结果">
    <li v-for="item in outcomes" :key="item.path">
      <span class="transfer-path"><code>{{ item.path }}</code><template v-if="item.state === 'succeeded' && item.destination"> → <code>/{{ item.destination }}</code></template></span>
      <span :class="'batch-' + item.state">{{ labels[item.state] }}<template v-if="'error' in item">：{{ item.error }}</template></span>
      <div v-if="item.state === 'succeeded' && item.changedPaths?.length" class="copy-changes">
        <p>复制期间检测到以下源路径有变更，副本内容可能与当前源文件不同。</p>
        <ul aria-label="复制期间有变更的源路径"><li v-for="(path, index) in item.changedPaths" :key="index"><code>/{{ path }}</code></li></ul>
      </div>
      <span v-if="item.state === 'succeeded' && item.itemCount && item.itemCount > 1" class="copy-count">已复制 {{ item.itemCount }} 项</span>
    </li>
  </ul>
</template>
