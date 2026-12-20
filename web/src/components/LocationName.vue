<template>
  <a v-if="location.url" :href="location.url" :class="{ 'link-secondary': muted }"><template v-if="icon"><i class="bi bi-geo-alt-fill"></i>&nbsp;</template><span class="d-none d-md-inline">{{ location.name }}</span><span class="d-md-none">{{ shortName }}</span></a>
  <span v-else><template v-if="icon"><i class="bi bi-geo-alt-fill"></i>&nbsp;</template><span class="d-none d-md-inline">{{ location.name }}</span><span class="d-md-none">{{ shortName }}</span></span>
</template>

<script setup lang="ts">
// A session's location, linked to its page when it has one. Below
// Bootstrap's md breakpoint a trailing "Park" is dropped, to save space in
// the session listing
import { computed } from 'vue'
import type { SessionLocation } from '@pfnext/shared'

const props = defineProps<{ location: SessionLocation; muted?: boolean; icon?: boolean }>()

// Only a separate final word, so "Victoria Park" becomes "Victoria" but a
// name that is just "Park" is kept
const shortName = computed(() => props.location.name.replace(/(\S)\s+park\s*$/i, '$1'))
</script>
