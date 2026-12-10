<script setup lang="ts">
import { computed } from 'vue'
import type { Entry } from '../api'
import { fileIcon } from '../fileIcons'

const props = defineProps<{ entry: Entry }>()
const look = computed(() => fileIcon(props.entry))
</script>

<template>
  <span
    v-if="'glyph' in look" class="file-icon seti-icon" aria-hidden="true"
    :style="{ '--seti-light': look.lightColor, '--seti-dark': look.darkColor }"
  >{{ look.glyph }}</span>
  <span v-else class="file-icon" :class="'tone-' + look.tone" aria-hidden="true">
    <component :is="look.icon" :stroke-width="1.8" />
  </span>
</template>
