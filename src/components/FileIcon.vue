<script setup lang="ts">
import { computed } from 'vue'
import { File, FileAudio, FileImage, FileSymlink, FileText, FileVideo, Folder, Package } from 'lucide-vue-next'
import type { Entry } from '../api'

const props = defineProps<{ entry: Entry }>()
const look = computed(() => {
  if (props.entry.kind === 'directory') return { icon: Folder, tone: 'folder' }
  if (props.entry.kind === 'symlink') return { icon: FileSymlink, tone: 'link' }
  if (props.entry.kind === 'other') return { icon: Package, tone: 'other' }
  switch (props.entry.preview) {
    case 'text': return { icon: FileText, tone: 'document' }
    case 'image': return { icon: FileImage, tone: 'image' }
    case 'audio': return { icon: FileAudio, tone: 'audio' }
    case 'video': return { icon: FileVideo, tone: 'video' }
    default: return { icon: File, tone: 'other' }
  }
})
</script>

<template>
  <span class="file-icon" :class="'tone-' + look.tone" aria-hidden="true"><component :is="look.icon" :size="19" :stroke-width="1.8" /></span>
</template>
