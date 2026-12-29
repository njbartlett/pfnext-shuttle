// The admins' locations page: the list with session counts, creating and
// changing a location with the picker (optionally changing the upcoming
// sessions there too), and deleting one. API calls are mocked, and the map is
// a stub (Leaflet does not run in jsdom).
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h } from 'vue'
import { flushPromises, type VueWrapper } from '@vue/test-utils'
import {
  createLocation, deleteLocation, findPlaceAt, listLocations, listLocationUsage, updateLocation, type LocationPreset
} from '@pfnext/shared'
import LocationsAdminView from './LocationsAdminView.vue'
import ConfirmModal from '@/components/ConfirmModal.vue'
import { timezoneAt } from '@/components/locationPicker'
import { apiError } from '@/stores/apiError'
import { setUser } from '@/stores/auth'
import { ADMIN, LOCATION, MEMBER } from '@/testing/fixtures'
import { mountAt } from '@/testing/mount'

vi.mock('@pfnext/shared', () => import('@/testing/sharedMock').then((m) => m.mockedShared()))

// Marked as a module, so that defineAsyncComponent takes its default export
const MapStub = defineComponent({
  name: 'LocationMap',
  props: { pin: { type: Object, default: null }, center: { type: Object, required: true } },
  emits: ['pick'],
  setup: () => () => h('div')
})
vi.mock('@/components/LocationMap.vue', () => ({ __esModule: true, default: MapStub }))

const TRENT: LocationPreset = {
  id: 4, name: 'Trent Park', address: 'Trent Park, London EN4 0PS', url: null, latitude: null, longitude: null, timezone: 'Europe/London'
}
const GARDENS = { name: 'Piccadilly Gardens', address: 'Piccadilly Gardens, Manchester, United Kingdom', latitude: 53.4809, longitude: -2.2369 }

let wrapper: VueWrapper | undefined

async function open() {
  ;({ wrapper } = await mountAt(LocationsAdminView, '/locations_admin.html', { attachTo: document.body }))
}

function row(id: number) {
  return wrapper!.get(`#location-${id}`)
}

function value(selector: string): string {
  return (wrapper!.get(selector).element as HTMLInputElement).value
}

function submit() {
  return wrapper!.get('#editLocationSubmit')
}

function modalEvent(name: 'shown.bs.modal' | 'hidden.bs.modal'): Promise<void> {
  return new Promise((resolve) => document.addEventListener(name, () => resolve(), { once: true }))
}

// Loads the time zone data, which takes longer than flushPromises waits
beforeAll(async () => {
  await timezoneAt({ latitude: 0, longitude: 0 })
})

beforeEach(() => {
  vi.clearAllMocks()
  vi.mocked(listLocations).mockResolvedValue([LOCATION, TRENT])
  vi.mocked(listLocationUsage).mockResolvedValue([
    { id: LOCATION.id, sessions: 120, upcoming_sessions: 6 },
    { id: TRENT.id, sessions: 1, upcoming_sessions: 0 }
  ])
  setUser(ADMIN)
})

afterEach(() => {
  wrapper?.unmount()
  wrapper = undefined
  setUser(null)
  expect(apiError.value).toBeNull()
})

describe('LocationsAdminView', () => {
  it('is only for admins', async () => {
    setUser(MEMBER)
    await open()

    expect(wrapper!.text()).toContain('This page is only available to administrators.')
    expect(listLocations).not.toHaveBeenCalled()
  })

  it('lists the locations with their sessions, and those not on the map', async () => {
    await open()

    expect(row(LOCATION.id).text()).toContain('Oak Hill Park')
    expect(row(LOCATION.id).text()).toContain('6 / 120')
    expect(row(LOCATION.id).text()).not.toContain('Not on the map')
    expect(row(TRENT.id).text()).toContain('0 / 1')
    expect(row(TRENT.id).text()).toContain('Not on the map: no weather forecasts')
  })

  it('creates a location placed on the map', async () => {
    vi.mocked(findPlaceAt).mockResolvedValue(GARDENS)
    const created: LocationPreset = { id: 9, ...GARDENS, url: null, timezone: 'Europe/London' }
    vi.mocked(createLocation).mockResolvedValue(created)
    await open()

    expect(wrapper!.get('h5.card-header:not(.d-flex)').text()).toBe('New Location')
    // The map starts at the first location on it
    expect(wrapper!.getComponent(MapStub).props('center')).toEqual({ latitude: LOCATION.latitude, longitude: LOCATION.longitude })
    expect(submit().attributes('disabled')).toBeDefined()

    wrapper!.getComponent(MapStub).vm.$emit('pick', { latitude: GARDENS.latitude, longitude: GARDENS.longitude })
    await flushPromises()
    expect(value('#editLocationName')).toBe('Piccadilly Gardens')
    await wrapper!.get('#editLocationUrl').setValue('https://example.org/gardens')
    vi.mocked(listLocations).mockResolvedValue([LOCATION, created, TRENT])
    await submit().trigger('click')
    await flushPromises()

    expect(createLocation).toHaveBeenCalledExactlyOnceWith({ ...GARDENS, url: 'https://example.org/gardens', timezone: 'Europe/London' })
    expect(wrapper!.text()).toContain('Created Piccadilly Gardens')
    // Now editing it
    expect(row(9).classes()).toContain('table-active')
    expect(wrapper!.get('h5.card-header:not(.d-flex)').text()).toBe('Edit Location')
  })

  it('changes a location, and its upcoming sessions unless asked not to', async () => {
    vi.mocked(updateLocation).mockResolvedValue({ location: { ...LOCATION, name: 'Oak Hill' }, sessions_updated: 6 })
    await open()

    await row(LOCATION.id).get('button[title="Edit Oak Hill Park"]').trigger('click')
    expect(value('#editLocationName')).toBe('Oak Hill Park')
    const updateSessions = wrapper!.get('#editLocationUpdateSessions')
    expect(wrapper!.get('label[for="editLocationUpdateSessions"]').text()).toBe('Also change the 6 upcoming sessions held here')
    expect((updateSessions.element as HTMLInputElement).checked).toBe(true)

    await wrapper!.get('#editLocationName').setValue('Oak Hill')
    await submit().trigger('click')
    await flushPromises()
    const details = { name: 'Oak Hill', address: LOCATION.address, url: null, latitude: LOCATION.latitude, longitude: LOCATION.longitude, timezone: 'Europe/London' }
    expect(updateLocation).toHaveBeenLastCalledWith(LOCATION.id, details, true)
    expect(wrapper!.text()).toContain('Saved, with 6 upcoming sessions')

    await wrapper!.get('#editLocationUpdateSessions').setValue(false)
    await submit().trigger('click')
    await flushPromises()
    expect(updateLocation).toHaveBeenLastCalledWith(LOCATION.id, details, false)
    expect(wrapper!.text()).toContain('Saved!')
  })

  it('needs a location not on the map placed on it before saving', async () => {
    await open()

    await row(TRENT.id).get('a').trigger('click')
    // No upcoming sessions there, so nothing to offer to change
    expect(wrapper!.find('#editLocationUpdateSessions').exists()).toBe(false)
    expect(wrapper!.text()).toContain('Find the location, or click the map to place the pin')
    expect(submit().attributes('disabled')).toBeDefined()
  })

  it('deletes a location once confirmed', async () => {
    vi.mocked(deleteLocation).mockResolvedValue(undefined)
    await open()

    const shown = modalEvent('shown.bs.modal')
    await row(LOCATION.id).get('button[title="Delete Oak Hill Park"]').trigger('click')
    await shown
    const modal = wrapper!.getComponent(ConfirmModal)
    expect(modal.text()).toContain('The 120 sessions held there (6 upcoming) will keep their copy of its details')
    expect(deleteLocation).not.toHaveBeenCalled()

    const hidden = modalEvent('hidden.bs.modal')
    await modal.findAll('button').find((button) => button.text() === 'Delete')!.trigger('click')
    await hidden
    await flushPromises()
    expect(deleteLocation).toHaveBeenCalledWith(LOCATION.id)
    expect(listLocations).toHaveBeenCalledTimes(2)
  })
})
