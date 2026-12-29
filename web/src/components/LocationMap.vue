<template>
  <div ref="container" class="location-map border rounded" role="application" aria-label="Map: click to place the pin, or drag it"></div>
</template>

<script setup lang="ts">
// An OpenStreetMap map with one pin, for choosing a position: clicking the
// map or dragging the pin emits pick. The only module that loads Leaflet, so
// load it asynchronously (as LocationPicker does) to keep Leaflet out of the
// main bundle.
//
// The tiles come straight from OpenStreetMap, under its tile usage policy
// (https://operations.osmfoundation.org/policies/tiles/): light, interactive
// use only, with the attribution shown, never bulk or offline downloads.
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import L from 'leaflet'
import 'leaflet/dist/leaflet.css'
import type { Position } from './locationPicker'

const TILE_URL = 'https://tile.openstreetmap.org/{z}/{x}/{y}.png'
const ATTRIBUTION = '&copy; <a href="https://www.openstreetmap.org/copyright">OpenStreetMap</a> contributors'
// Close enough to pick out a spot in a park
const PIN_ZOOM = 16
const OVERVIEW_ZOOM = 11

const props = defineProps<{
  // Where the pin is, or null for none yet
  pin: Position | null
  // Where to look when there is no pin
  center: Position
}>()

const emit = defineEmits<{ pick: [position: Position] }>()

const container = ref<HTMLElement | null>(null)
let map: L.Map | null = null
let marker: L.Marker | null = null

// Bootstrap's map pin icon, with its point at the position. Leaflet's own
// marker images do not survive bundling.
const PIN_ICON = L.divIcon({
  className: 'location-map-pin',
  html: '<i class="bi bi-geo-alt-fill"></i>',
  iconSize: [32, 32],
  iconAnchor: [16, 30]
})

function latLng(position: Position): L.LatLng {
  return L.latLng(position.latitude, position.longitude)
}

function positionOf(latLng: L.LatLng): Position {
  // Wrapped, in case the map was panned round the world
  const wrapped = latLng.wrap()
  return { latitude: wrapped.lat, longitude: wrapped.lng }
}

function showPin(pin: Position | null) {
  if (!map) {
    return
  }
  if (pin === null) {
    marker?.remove()
    marker = null
    return
  }
  if (marker) {
    marker.setLatLng(latLng(pin))
  } else {
    marker = L.marker(latLng(pin), { icon: PIN_ICON, draggable: true, keyboard: false })
      .on('dragend', () => emit('pick', positionOf(marker!.getLatLng())))
      .addTo(map)
  }
  // A pin placed elsewhere, as by a search, is brought into view
  if (!map.getBounds().contains(latLng(pin))) {
    map.setView(latLng(pin), Math.max(map.getZoom(), PIN_ZOOM))
  }
}

onMounted(() => {
  map = L.map(container.value!, { scrollWheelZoom: false })
  map.attributionControl.setPrefix(false)
  L.tileLayer(TILE_URL, { maxZoom: 19, attribution: ATTRIBUTION }).addTo(map)
  map.setView(latLng(props.pin ?? props.center), props.pin ? PIN_ZOOM : OVERVIEW_ZOOM)
  map.on('click', (event: L.LeafletMouseEvent) => emit('pick', positionOf(event.latlng)))
  showPin(props.pin)
})

watch(() => props.pin, showPin)

watch(() => props.center, (center) => {
  if (map && !props.pin) {
    map.setView(latLng(center), OVERVIEW_ZOOM)
  }
})

onBeforeUnmount(() => {
  map?.remove()
  map = null
  marker = null
})
</script>

<style scoped>
.location-map {
  height: 300px;
  /* Below Bootstrap's dropdowns and modals, which Leaflet's panes would cover */
  z-index: 0;
}

.location-map :deep(.location-map-pin) {
  color: var(--bs-danger);
  font-size: 32px;
  line-height: 1;
  text-shadow: 0 0 2px #fff;
}
</style>
