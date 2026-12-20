<template>
  <a v-if="trainer.url" :href="trainer.url" :class="{ 'link-secondary': muted }"><template v-if="icon"><i class="bi bi-person-arms-up"></i>&nbsp;</template><template v-if="full">{{ trainer.name }}</template><template v-else><span class="d-none d-md-inline">{{ trainer.name }}</span><span class="d-md-none">{{ firstName }}</span></template></a>
  <span v-else><template v-if="icon"><i class="bi bi-person-arms-up"></i>&nbsp;</template><template v-if="full">{{ trainer.name }}</template><template v-else><span class="d-none d-md-inline">{{ trainer.name }}</span><span class="d-md-none">{{ firstName }}</span></template></span>
</template>

<script setup lang="ts">
// A session's trainer, linked to their page when they have one. Below
// Bootstrap's md breakpoint only the first name is shown, to save space in
// the session listing, unless full is set. Pass :icon="false" to leave out
// the trainer icon
import { computed } from 'vue'
import type { SessionTrainer } from '@pfnext/shared'

const props = withDefaults(defineProps<{ trainer: SessionTrainer; muted?: boolean; icon?: boolean; full?: boolean }>(), { icon: true })

const firstName = computed(() => props.trainer.name.trim().split(/\s+/)[0] || props.trainer.name)
</script>
