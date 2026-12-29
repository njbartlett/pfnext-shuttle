<template>
  <div class="container">
    <PageTitle />

    <div v-if="!isAdmin" class="alert alert-danger my-3" role="alert">
      <i class="bi bi-exclamation-triangle-fill"></i>&nbsp;This page is only available to administrators.
    </div>

    <div v-else class="my-3 row g-3">
      <!-- Location list -->
      <div class="col-lg-5">
        <div class="card">
          <h5 class="card-header d-flex align-items-center">
            <span>Locations</span>
            <button type="button" class="btn btn-primary btn-sm ms-auto" @click="startNew"><i class="bi bi-plus-circle"></i>&nbsp;New Location</button>
          </h5>
          <div class="card-body">
            <div v-if="loaded && locations.length === 0" class="alert alert-secondary mb-0" role="alert">
              <em>There are no locations yet.</em>
            </div>
            <div v-else class="table-responsive">
              <table class="table table-hover table-sm align-middle mb-0">
                <thead>
                  <tr>
                    <th scope="col">Name</th>
                    <th scope="col" class="text-end" title="Upcoming sessions, and all sessions, held there">Sessions</th>
                    <th scope="col"></th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-for="location in locations" :id="'location-' + location.id" :key="location.id" :class="{ 'table-active': editingId === location.id }">
                    <td>
                      <a href="#" @click.prevent="edit(location)">{{ location.name }}</a>
                      <div v-if="location.address" class="small text-secondary">{{ location.address }}</div>
                      <div v-if="!positionOf(location)" class="small text-warning-emphasis"><i class="bi bi-exclamation-circle"></i> Not on the map: no weather forecasts</div>
                    </td>
                    <td class="text-end text-nowrap">
                      <span :title="`${usageOf(location).upcoming_sessions} upcoming, ${usageOf(location).sessions} in all`">
                        {{ usageOf(location).upcoming_sessions }} <span class="text-secondary">/ {{ usageOf(location).sessions }}</span>
                      </span>
                    </td>
                    <td class="text-end text-nowrap">
                      <div class="btn-group btn-group-sm" role="group">
                        <button type="button" class="btn btn-outline-primary" :title="'Edit ' + location.name" :aria-label="'Edit ' + location.name" @click="edit(location)"><i class="bi bi-pencil" aria-hidden="true"></i></button>
                        <button type="button" class="btn btn-outline-danger" :title="'Delete ' + location.name" :aria-label="'Delete ' + location.name" @click="askDelete(location)"><i class="bi bi-trash-fill" aria-hidden="true"></i></button>
                      </div>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </div>
          <div class="card-footer text-secondary small">
            These are the locations offered when creating a session; a session can also be held somewhere else.
            Each session keeps its own copy of its location's details, so changing or deleting a location leaves past sessions as they were.
          </div>
        </div>
      </div>

      <!-- Create / edit form -->
      <div class="col-lg-7">
        <div class="card">
          <h5 class="card-header">{{ editingId === null ? 'New Location' : 'Edit Location' }}</h5>
          <div class="card-body">
            <form @submit.prevent="save">
              <LocationPicker :key="pickerKey" v-model="picked" id-prefix="editLocation" :center="pickerCenter" @update:model-value="outcome = null" />
              <div v-if="editingId !== null && upcomingSessions > 0" class="form-check mt-3">
                <input id="editLocationUpdateSessions" v-model="updateSessions" class="form-check-input" type="checkbox">
                <label for="editLocationUpdateSessions" class="form-check-label">
                  Also change the {{ upcomingSessions === 1 ? 'upcoming session' : `${upcomingSessions} upcoming sessions` }} held here
                </label>
              </div>
            </form>
          </div>
          <div class="d-flex card-footer align-items-center">
            <div class="me-auto p-2">
              <span v-if="outcome" :class="outcome.isError ? 'text-danger' : 'text-success'">{{ outcome.message }}</span>
            </div>
            <div v-if="editingId !== null" class="p-2">
              <button type="button" class="btn btn-outline-secondary" @click="startNew">Cancel</button>
            </div>
            <div class="p-2">
              <button id="editLocationSubmit" type="button" class="btn btn-primary" :disabled="error !== null" @click="save">
                {{ editingId === null ? 'Create' : 'Save' }}
              </button>
            </div>
          </div>
        </div>
      </div>
    </div>

    <ConfirmModal ref="deleteModal" title="Delete Location" icon="bi-exclamation-triangle-fill" header-class="text-bg-danger" confirm-label="Delete" confirm-icon="bi-trash" confirm-class="btn-danger" @confirm="confirmDelete">
      <template v-if="deleting">
        <p>Are you sure you want to delete <strong>{{ deleting.name }}</strong>?</p>
        <p v-if="usageOf(deleting).sessions > 0">
          {{ usageOf(deleting).sessions === 1 ? 'The session' : `The ${usageOf(deleting).sessions} sessions` }} held there
          ({{ usageOf(deleting).upcoming_sessions }} upcoming) will keep their copy of its details, but it will no longer be offered for new sessions.
        </p>
        <p v-else>No sessions are held there. It will no longer be offered for new sessions.</p>
      </template>
    </ConfirmModal>
  </div>
</template>

<script setup lang="ts">
// The admins' list of locations, the places sessions are usually held: add,
// change (on a map, with LocationPicker) and delete them. Changing one can
// also change the upcoming sessions held there.
import { computed, ref, watch } from 'vue'
import {
  createLocation, deleteLocation, listLocations, listLocationUsage, updateLocation, type LocationPreset, type LocationUsage
} from '@pfnext/shared'
import ConfirmModal from '@/components/ConfirmModal.vue'
import LocationPicker from '@/components/LocationPicker.vue'
import {
  emptyPickedLocation, pickedFrom, pickedLocationError, positionOf, toLocationDetails, type PickedLocation
} from '@/components/locationPicker'
import PageTitle from '@/components/PageTitle.vue'
import { isAdmin } from '@/stores/auth'
import { tryApi } from '@/stores/apiError'

const locations = ref<LocationPreset[]>([])
const usage = ref<LocationUsage[]>([])
const loaded = ref(false)
// The location being edited, or null for a new one
const editingId = ref<number | null>(null)
const picked = ref<PickedLocation>(emptyPickedLocation())
// Changes for each location edited, so that the picker starts afresh
const pickerKey = ref(0)
const updateSessions = ref(true)
const outcome = ref<{ message: string; isError: boolean } | null>(null)
const deleting = ref<LocationPreset | null>(null)
const deleteModal = ref<InstanceType<typeof ConfirmModal> | null>(null)

const error = computed(() => pickedLocationError(picked.value))

function usageOf(location: LocationPreset): LocationUsage {
  return usage.value.find((u) => u.id === location.id) ?? { id: location.id, sessions: 0, upcoming_sessions: 0 }
}

const upcomingSessions = computed(() => {
  const location = locations.value.find((l) => l.id === editingId.value)
  return location ? usageOf(location).upcoming_sessions : 0
})

// A new location's map starts at the first location on the map
const pickerCenter = computed(() => {
  const editing = locations.value.find((l) => l.id === editingId.value)
  const onMap = (editing && positionOf(editing) ? editing : null) ?? locations.value.find((l) => positionOf(l))
  return onMap ? positionOf(onMap) : null
})

async function load() {
  if (!isAdmin.value) {
    return
  }
  const [locationList, usageList] = await Promise.all([tryApi(() => listLocations()), tryApi(() => listLocationUsage())])
  locations.value = locationList ?? []
  usage.value = usageList ?? []
  loaded.value = true
}

function fill(location: LocationPreset | null) {
  editingId.value = location?.id ?? null
  picked.value = location ? pickedFrom(location) : emptyPickedLocation()
  updateSessions.value = true
  pickerKey.value++
}

function startNew() {
  fill(null)
  outcome.value = null
}

function edit(location: LocationPreset) {
  fill(location)
  outcome.value = null
}

function plural(count: number, noun: string): string {
  return `${count} ${noun}${count === 1 ? '' : 's'}`
}

async function save() {
  if (error.value !== null) {
    return
  }
  const details = toLocationDetails(picked.value)
  if (editingId.value === null) {
    const created = await tryApi(() => createLocation(details))
    if (created) {
      await load()
      fill(created)
      outcome.value = { message: `Created ${created.name}`, isError: false }
    }
  } else {
    const id = editingId.value
    const changeSessions = updateSessions.value && upcomingSessions.value > 0
    const updated = await tryApi(() => updateLocation(id, details, changeSessions))
    if (updated) {
      await load()
      fill(updated.location)
      outcome.value = {
        message: changeSessions ? `Saved, with ${plural(updated.sessions_updated, 'upcoming session')}` : 'Saved!',
        isError: false
      }
    }
  }
}

function askDelete(location: LocationPreset) {
  deleting.value = location
  deleteModal.value?.show()
}

async function confirmDelete() {
  if (!deleting.value) {
    return
  }
  const id = deleting.value.id
  const done = await tryApi(async () => {
    await deleteLocation(id)
    return true
  })
  if (done) {
    if (editingId.value === id) {
      startNew()
    }
    deleting.value = null
    await load()
  }
}

watch(isAdmin, load, { immediate: true })
</script>
