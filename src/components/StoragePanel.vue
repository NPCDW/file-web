<script setup lang="ts">
import { computed, nextTick, ref, useId, watch } from 'vue'
import { ChevronUp } from 'lucide-vue-next'
import type { StorageInfo } from '../api'
import StorageUsage from './StorageUsage.vue'

const props = defineProps<{ storage: StorageInfo }>()
const expanded = ref(false)
const pointerIsHovering = ref(false)
const panelId = useId()
const rootCard = ref<HTMLElement>()
const list = ref<HTMLElement>()
const cardHeight = ref(86)
const scrollOffset = ref(0)
const mountedVolumes = computed(() => props.storage.volumes?.filter(volume => volume.path !== '') ?? [])
const stackDepth = computed(() => Math.min(mountedVolumes.value.length, 3))

watch(rootCard, (element, _, onCleanup) => {
  if (!element) return
  const measure = () => { cardHeight.value = element.getBoundingClientRect().height }
  const observer = new ResizeObserver(measure)
  observer.observe(element)
  measure()
  onCleanup(() => observer.disconnect())
}, { flush: 'post' })

function updateScroll() {
  const element = list.value
  if (element) scrollOffset.value = element.scrollHeight - element.clientHeight - element.scrollTop
}

// The list height also changes with the viewport, independently of the card height.
watch(list, (element, _, onCleanup) => {
  if (!element) return
  const observer = new ResizeObserver(updateScroll)
  observer.observe(element)
  onCleanup(() => observer.disconnect())
}, { flush: 'post' })

watch([cardHeight, () => mountedVolumes.value.length, list], async () => {
  await nextTick()
  if (list.value) list.value.scrollTop = list.value.scrollHeight
  updateScroll()
}, { flush: 'post' })

function pointerEnter(event: PointerEvent) {
  if (event.pointerType === 'mouse') {
    pointerIsHovering.value = true
    expanded.value = true
  }
}

function pointerLeave(event: PointerEvent) {
  if (event.pointerType === 'mouse') {
    pointerIsHovering.value = false
    expanded.value = false
  }
}

function focusOut(event: FocusEvent) {
  const element = event.currentTarget as HTMLElement
  if (event.relatedTarget instanceof Node && element.contains(event.relatedTarget)) return
  expanded.value = false
}

function toggleExpanded() {
  expanded.value = pointerIsHovering.value || !expanded.value
}
</script>

<template>
  <StorageUsage v-if="!mountedVolumes.length" :storage="storage" />
  <section
    v-else
    class="storage-panel"
    :class="{ 'is-expanded': expanded }"
    :style="{
      '--stack-depth': stackDepth,
      '--volume-count': mountedVolumes.length,
      '--card-height': cardHeight + 'px',
      '--card-step': cardHeight + 8 + 'px',
      '--scroll-offset': scrollOffset + 'px',
    }"
    aria-label="存储空间"
    @pointerenter="pointerEnter"
    @pointerleave="pointerLeave"
    @focusout="focusOut"
    @keydown.esc.stop.prevent="expanded = false"
  >
    <div ref="rootCard" class="storage-stack">
      <StorageUsage class="storage-front" :storage="storage" label="/" />
      <button
        type="button"
        class="storage-toggle"
        :aria-label="'存储空间，' + (mountedVolumes.length + 1) + ' 块磁盘'"
        :aria-expanded="expanded"
        :aria-controls="panelId"
        @click="toggleExpanded"
      >
        <span class="storage-count">{{ mountedVolumes.length + 1 }} 块磁盘<ChevronUp :size="12" class="storage-chevron" aria-hidden="true" /></span>
      </button>
    </div>
    <div
      :id="panelId"
      ref="list"
      class="storage-list"
      role="region"
      aria-label="挂载磁盘"
      :aria-hidden="!expanded"
      :inert="!expanded"
      :tabindex="expanded ? 0 : -1"
      @scroll="updateScroll"
    >
      <div class="storage-list-inner">
        <StorageUsage
          v-for="(volume, index) in mountedVolumes"
          :key="volume.path"
          class="storage-volume"
          :style="{
            '--position': index + 1,
            '--layer': Math.min(index + 1, 3),
            '--open-delay': Math.min(index, 6) * 65 + 'ms',
            '--close-delay': Math.min(mountedVolumes.length - index - 1, 6) * 55 + 'ms',
          }"
          :storage="volume"
          :label="'/' + volume.path"
        />
      </div>
    </div>
  </section>
</template>

<style scoped>
.storage-panel {
  position: relative;
  isolation: isolate;
  margin-bottom: 10px;
  padding-top: calc(var(--stack-depth) * 6px);
}
.storage-stack {
  position: relative;
  z-index: 1;
}
.storage-stack .storage-front {
  margin-bottom: 0;
  box-shadow: 0 3px 8px rgb(38 37 82 / 5%);
}
.storage-list {
  position: absolute;
  z-index: 0;
  right: 0;
  bottom: 0;
  left: 0;
  height: calc(var(--card-height) + var(--volume-count) * var(--card-step));
  max-height: calc(var(--card-height) + min(420px, 55dvh));
  overflow-y: auto;
  overflow-x: hidden;
  overscroll-behavior: contain;
  scrollbar-width: none;
  pointer-events: none;
}
.is-expanded .storage-list {
  pointer-events: auto;
}
.storage-list-inner {
  position: relative;
  height: calc(var(--card-height) + var(--volume-count) * var(--card-step));
}
.storage-panel .storage-volume {
  position: absolute;
  z-index: calc(var(--volume-count) - var(--position));
  right: 0;
  bottom: 0;
  left: 0;
  height: var(--card-height);
  min-width: 0;
  margin-bottom: 0;
  transform: translateY(calc(-1 * var(--scroll-offset) - var(--layer) * 6px)) scaleX(calc(1 - var(--layer) * .05));
  transform-origin: center bottom;
  transition: transform .34s cubic-bezier(.22, 1, .36, 1);
  transition-delay: var(--close-delay);
}
.is-expanded .storage-volume {
  transform: translateY(calc(-1 * var(--position) * var(--card-step)));
  transition-delay: var(--open-delay);
}
.storage-toggle {
  position: absolute;
  inset: 0;
  display: flex;
  align-items: flex-start;
  width: 100%;
  padding: 9px 40px 0 46px;
  border: 1px solid transparent;
  border-radius: 10px;
  background: transparent;
  color: var(--muted);
  text-align: left;
  font-size: 10px;
  transition: border-color .2s ease;
}
.storage-toggle:hover,
.storage-toggle[aria-expanded='true'] {
  border-color: var(--strong-line);
}
.storage-count {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  line-height: 18px;
  white-space: nowrap;
}
.storage-chevron {
  flex: none;
  transition: transform .2s ease;
}
.is-expanded .storage-chevron {
  transform: rotate(180deg);
}
@media (max-width: 1060px) {
  .storage-toggle {
    padding-top: 8px;
    padding-left: 42px;
  }
}
@media (prefers-reduced-motion: reduce) {
  .storage-chevron,
  .storage-panel .storage-volume,
  .storage-toggle {
    transition: none;
  }
}
</style>
