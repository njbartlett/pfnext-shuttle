<template>
  <a v-if="trainer.url" :href="trainer.url" :class="{ 'link-secondary': muted }"><i class="bi bi-person-arms-up"></i>&nbsp;<span class="d-none d-md-inline">{{ trainer.name }}</span><span class="d-md-none">{{ firstName }}</span></a>
  <span v-else><i class="bi bi-person-arms-up"></i>&nbsp;<span class="d-none d-md-inline">{{ trainer.name }}</span><span class="d-md-none">{{ firstName }}</span></span>
</template>

<script setup lang="ts">
// A session's trainer, linked to their page when they have one. Below
// Bootstrap's md breakpoint only the first name is shown, to save space in
// the session listing
import { computed } from 'vue'
import type { SessionTrainer } from '@pfnext/shared'

const props = defineProps<{ trainer: SessionTrainer; muted?: boolean }>()

const firstName = computed(() => props.trainer.name.trim().split(/\s+/)[0] || props.trainer.name)
</script>
