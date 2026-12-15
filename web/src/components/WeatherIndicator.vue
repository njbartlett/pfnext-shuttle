<template>
  <span v-if="period" class="weather-indicator text-nowrap" :title="description">
    <i class="bi" :class="symbol.icon" aria-hidden="true"></i>
    <span class="visually-hidden">{{ symbol.label }}</span>
    <template v-if="period.air_temperature !== null">&nbsp;{{ displayTemperature(period.air_temperature) }}</template>
  </span>
</template>

<script setup lang="ts">
// The forecast for a session: an icon for the weather and the temperature,
// with the details in the tooltip. Shows nothing without a forecast.
import { computed } from 'vue'
import { displayTemperature, displayVenueTime, weatherSymbol, type ForecastPeriod } from '@pfnext/shared'

const props = defineProps<{ period: ForecastPeriod | null }>()

const symbol = computed(() => weatherSymbol(props.period?.symbol_code ?? ''))

const description = computed(() => {
  const period = props.period
  if (!period) {
    return ''
  }
  const parts = [symbol.value.label]
  if (period.air_temperature !== null) {
    parts.push(displayTemperature(period.air_temperature))
  }
  if (period.precipitation_amount) {
    parts.push(`${period.precipitation_amount} mm precipitation`)
  }
  if (period.wind_speed !== null) {
    parts.push(`wind ${Math.round(period.wind_speed)} m/s`)
  }
  const span = period.hours === 1 ? 'hour' : `${period.hours} hours`
  return `${parts.join(', ')}. Forecast for the ${span} from ${displayVenueTime(period.start)}.`
})
</script>
