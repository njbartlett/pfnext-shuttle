<template>
  <a v-if="href" :href="href" :class="{ 'link-secondary': muted }" v-bind="mapUrl ? { target: '_blank', rel: 'noopener', title: 'View on OpenStreetMap' } : {}"><template v-if="icon"><i class="bi bi-geo-alt-fill"></i>&nbsp;</template><template v-if="full">{{ location.name }}</template><template v-else><span class="d-none d-md-inline">{{ location.name }}</span><span class="d-md-none">{{ shortName }}</span></template></a>
  <span v-else><template v-if="icon"><i class="bi bi-geo-alt-fill"></i>&nbsp;</template><template v-if="full">{{ location.name }}</template><template v-else><span class="d-none d-md-inline">{{ location.name }}</span><span class="d-md-none">{{ shortName }}</span></template></span>
</template>

<script setup lang="ts">
// A session's location, linked to its page when it has one, or with mapLink
// to OpenStreetMap's map of it when it has coordinates. Below Bootstrap's md
// breakpoint a trailing "Park" is dropped, to save space in the session
// listing, unless full is set
import { computed } from 'vue'
import { openStreetMapUrl, type SessionLocation } from '@pfnext/shared'

const props = defineProps<{ location: SessionLocation; muted?: boolean; icon?: boolean; full?: boolean; mapLink?: boolean }>()

// Only a separate final word, so "Victoria Park" becomes "Victoria" but a
// name that is just "Park" is kept
const shortName = computed(() => props.location.name.replace(/(\S)\s+park\s*$/i, '$1'))

const mapUrl = computed(() => {
  const { latitude, longitude } = props.location
  return props.mapLink && latitude !== null && longitude !== null ? openStreetMapUrl(latitude, longitude) : null
})

const href = computed(() => mapUrl.value ?? props.location.url)
</script>
