<script setup lang="ts">
import { computed } from 'vue'
import { HardDrive } from 'lucide-vue-next'
import type { StorageCapacity } from '../api'
import { formatSize } from '../files'

const props = defineProps<{ storage: StorageCapacity; label?: string }>()

const ratio = computed(() => props.storage.total > 0
  ? Math.min(100, Math.max(0, (props.storage.used / props.storage.total) * 100))
  : 0)
const percent = computed(() => Math.round(ratio.value))
const level = computed(() => percent.value >= 95 ? 'danger' : percent.value >= 80 ? 'warning' : 'normal')
const used = computed(() => formatSize(props.storage.used))
const available = computed(() => formatSize(props.storage.available))
const total = computed(() => formatSize(props.storage.total))
</script>

<template>
  <section class="storage-card" :aria-label="label ? `${label} 存储空间` : '存储空间'">
    <div class="storage-header">
      <span class="storage-title" :title="label"><HardDrive :size="14" aria-hidden="true" /><span>{{ label ?? '存储空间' }}</span></span>
      <span class="storage-percent">{{ percent }}%</span>
    </div>
    <div
      class="storage-bar"
      role="progressbar"
      aria-label="存储空间使用率"
      :aria-valuenow="percent"
      aria-valuemin="0"
      aria-valuemax="100"
    >
      <div class="storage-bar-fill" :class="`storage-${level}`" :style="{ width: `${ratio}%` }"></div>
    </div>
    <dl class="storage-stats">
      <div :title="`已用 ${used}`"><dt>已用</dt><dd>{{ used }}</dd></div>
      <div :title="`剩余 ${available}`"><dt>剩余</dt><dd>{{ available }}</dd></div>
      <div :title="`总容量 ${total}`"><dt>总容量</dt><dd>{{ total }}</dd></div>
    </dl>
  </section>
</template>

<style scoped>
.storage-card {
  margin-bottom: 10px;
  padding: 9px 10px;
  border: 1px solid var(--line);
  border-radius: 10px;
  background: var(--surface-soft);
}
.storage-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  font-size: 12px;
}
.storage-title {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  font-weight: 650;
  color: var(--ink);
}
.storage-title > span {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.storage-title svg {
  flex: none;
  color: var(--muted);
}
.storage-percent {
  flex: none;
  color: var(--muted);
  font-weight: 650;
  font-variant-numeric: tabular-nums;
}
.storage-bar {
  height: 5px;
  margin: 7px 0 8px;
  overflow: hidden;
  border-radius: 999px;
  background: var(--line);
}
.storage-bar-fill {
  height: 100%;
  border-radius: inherit;
  transition: width .2s ease;
}
.storage-normal { background: var(--accent); }
.storage-warning { background: var(--warning); }
.storage-danger { background: var(--danger-fill); }
.storage-stats {
  display: flex;
  justify-content: space-between;
  gap: 6px;
  font-variant-numeric: tabular-nums;
}
.storage-stats > div {
  min-width: 0;
}
.storage-stats > div:nth-child(2) {
  text-align: center;
}
.storage-stats > div:last-child {
  text-align: right;
}
.storage-stats dt {
  color: var(--muted);
  font-size: 10px;
  line-height: 1.3;
}
.storage-stats dd {
  color: var(--ink);
  font-size: 11px;
  font-weight: 600;
  line-height: 1.35;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
@media (max-width: 1060px) {
  .storage-card {
    padding: 8px;
  }
  .storage-stats {
    gap: 4px;
  }
  .storage-stats dd {
    font-size: 10px;
  }
}
</style>
