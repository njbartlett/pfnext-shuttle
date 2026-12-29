<template>
  <div class="location-picker">
    <!-- Searching. Only on Find or Enter: Nominatim forbids searching as the user types. -->
    <div class="input-group mb-2">
      <input
        :id="idPrefix + 'Search'" v-model="searchText" type="search" class="form-control" placeholder="Search for a place"
        aria-label="Search for a place" @keydown.enter.prevent="search">
      <button :id="idPrefix + 'Find'" type="button" class="btn btn-outline-secondary" :disabled="searching || !searchText.trim()" @click="search">
        <span v-if="searching" class="spinner-border spinner-border-sm" aria-hidden="true"></span>
        <i v-else class="bi bi-search" aria-hidden="true"></i>
        Find
      </button>
    </div>
    <div v-if="searchMessage" class="form-text mb-2">{{ searchMessage }}</div>
    <div v-if="results.length" class="list-group mb-2">
      <button
        v-for="(place, index) in results" :key="index" type="button" class="list-group-item list-group-item-action"
        @click="choose(place)">
        <div class="fw-semibold">{{ place.name }}</div>
        <div class="small text-secondary">{{ place.address }}</div>
      </button>
    </div>

    <LocationMap :pin="pin" :center="pin ?? center ?? DEFAULT_CENTER" @pick="placePin" />
    <div class="form-text mb-2" :class="{ 'text-danger': !pin }">
      <template v-if="pin">
        {{ pin.latitude.toFixed(5) }}, {{ pin.longitude.toFixed(5) }}<template v-if="modelValue.timezone"> · {{ modelValue.timezone }}</template>
        <template v-if="naming"> · <span class="spinner-border spinner-border-sm" aria-hidden="true"></span> Finding the address&hellip;</template>
      </template>
      <template v-else>Find the location, or click the map to place the pin</template>
    </div>

    <div class="row g-2">
      <div class="col-md-4">
        <label :for="idPrefix + 'Name'" class="form-label">Name</label>
        <input
          :id="idPrefix + 'Name'" :value="modelValue.name" class="form-control" :class="{ 'is-invalid': !modelValue.name.trim() }"
          maxlength="255" required @input="nameEdited($event)">
        <div class="invalid-feedback">The location needs a name</div>
      </div>
      <div class="col-md-8">
        <label :for="idPrefix + 'Address'" class="form-label">Address</label>
        <input :id="idPrefix + 'Address'" :value="modelValue.address" class="form-control" maxlength="1023" @input="update({ address: text($event) })">
      </div>
      <div class="col-12">
        <label :for="idPrefix + 'Url'" class="form-label">Link <span class="text-secondary">(optional)</span></label>
        <input
          :id="idPrefix + 'Url'" :value="modelValue.url" type="url" class="form-control" placeholder="https://"
          @input="update({ url: text($event) })">
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
// Choosing a location on an OpenStreetMap map: search for a place by name,
// or click the map or drag the pin, then adjust the name, address and link.
// Placing the pin finds its time zone and, from the server, suggests the
// address (and the name, until the user types one). Edits a PickedLocation
// with v-model; see locationPicker.ts for checking and sending it. The map's
// credit to OpenStreetMap also covers the places found, which come from it.
import { computed, defineAsyncComponent, ref } from 'vue'
import { findPlaceAt, searchPlaces, type Place } from '@pfnext/shared'
import { DEFAULT_CENTER, positionOf, timezoneAt, type PickedLocation, type Position } from './locationPicker'

// Loaded only when a picker is shown, as it brings in Leaflet
const LocationMap = defineAsyncComponent(() => import('./LocationMap.vue'))

const props = defineProps<{
  modelValue: PickedLocation
  // Prefixes the ids of the picker's inputs, which must be unique on the page
  idPrefix: string
  // Where the map looks before a position is chosen
  center?: Position | null
}>()

const emit = defineEmits<{ 'update:modelValue': [value: PickedLocation] }>()

const searchText = ref('')
const searching = ref(false)
const searchMessage = ref<string | null>(null)
const results = ref<Place[]>([])
// Whether the name is a suggestion, which placing the pin may replace,
// rather than one the user typed
const nameSuggested = ref(!props.modelValue.name)
// Counts pin placements, so that an address found for an earlier one is ignored
let placement = 0
const naming = ref(false)

const pin = computed(() => positionOf(props.modelValue))

function update(changes: Partial<PickedLocation>) {
  emit('update:modelValue', { ...props.modelValue, ...changes })
}

function text(event: Event): string {
  return (event.target as HTMLInputElement).value
}

function nameEdited(event: Event) {
  nameSuggested.value = false
  update({ name: text(event) })
}

async function search() {
  const query = searchText.value.trim()
  if (!query || searching.value) {
    return
  }
  searching.value = true
  searchMessage.value = null
  results.value = []
  try {
    results.value = await searchPlaces(query)
    if (!results.value.length) {
      searchMessage.value = `No places found for "${query}"`
    }
  } catch {
    searchMessage.value = 'Searching for places is unavailable just now. Click the map to place the pin instead.'
  } finally {
    searching.value = false
  }
}

// Fills in the place at once, and its time zone once found (the first
// lookup loads the boundary data), so that what the user types meanwhile is
// kept
async function choose(place: Place) {
  const thisPlacement = ++placement
  results.value = []
  naming.value = false
  const position = { latitude: place.latitude, longitude: place.longitude }
  nameSuggested.value = true
  update({ name: place.name, address: place.address, ...position, timezone: null })
  await findTimezone(position, thisPlacement)
}

async function findTimezone(position: Position, thisPlacement: number) {
  const timezone = await timezoneAt(position)
  if (thisPlacement === placement) {
    update({ timezone })
  }
}

async function placePin(position: Position) {
  const thisPlacement = ++placement
  results.value = []
  update({ ...position, timezone: null })
  await findTimezone(position, thisPlacement)
  if (thisPlacement !== placement) {
    return
  }
  naming.value = true
  try {
    const place = await findPlaceAt(position.latitude, position.longitude)
    if (place && thisPlacement === placement) {
      // The user's own name is kept, unless they have cleared it
      if (nameSuggested.value || !props.modelValue.name.trim()) {
        nameSuggested.value = true
        update({ address: place.address, name: place.name })
      } else {
        update({ address: place.address })
      }
    }
  } catch {
    // The address is only a suggestion: the user can type one
  } finally {
    if (thisPlacement === placement) {
      naming.value = false
    }
  }
}
</script>
