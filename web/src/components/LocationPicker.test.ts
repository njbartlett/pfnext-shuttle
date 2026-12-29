// The location picker: searching, choosing a result, placing the pin and the
// suggestions that follow, and the helpers in locationPicker.ts. The map is
// a stub (Leaflet does not run in jsdom); places come from mocked API calls
// and time zones from the real lookup.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h } from 'vue'
import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { ApiError, findPlaceAt, searchPlaces, type Place } from '@pfnext/shared'
import LocationPicker from './LocationPicker.vue'
import {
  emptyPickedLocation, pickedFrom, pickedLocationError, timezoneAt, toNewSessionLocation, type PickedLocation
} from './locationPicker'
import { LOCATION } from '@/testing/fixtures'

vi.mock('@pfnext/shared', () => import('@/testing/sharedMock').then((m) => m.mockedShared()))

const MapStub = defineComponent({
  name: 'LocationMap',
  props: { pin: { type: Object, default: null }, center: { type: Object, required: true } },
  emits: ['pick'],
  setup: () => () => h('div', { class: 'map-stub' })
})
// Marked as a module, so that defineAsyncComponent takes its default export
vi.mock('./LocationMap.vue', () => ({ __esModule: true, default: MapStub }))

const GARDENS: Place = { name: 'Piccadilly Gardens', address: 'Piccadilly Gardens, Manchester, United Kingdom', latitude: 53.4809, longitude: -2.2369 }
const DUBLIN: Place = { name: 'St Stephen\'s Green', address: 'St Stephen\'s Green, Dublin, Ireland', latitude: 53.3382, longitude: -6.2591 }

let wrapper: VueWrapper

async function mountPicker(start: PickedLocation = emptyPickedLocation(), center = { latitude: 51.6, longitude: -0.1 }) {
  wrapper = mount(LocationPicker, {
    props: {
      modelValue: start,
      idPrefix: 'test',
      center,
      'onUpdate:modelValue': (value: PickedLocation) => wrapper.setProps({ modelValue: value })
    }
  })
  await flushPromises()
}

function picked(): PickedLocation {
  return (wrapper.props() as { modelValue: PickedLocation }).modelValue
}

function map() {
  return wrapper.findComponent(MapStub)
}

async function search(text: string) {
  await wrapper.find('#testSearch').setValue(text)
  await wrapper.find('#testSearch').trigger('keydown', { key: 'Enter' })
  await flushPromises()
}

async function placePin(latitude: number, longitude: number) {
  map().vm.$emit('pick', { latitude, longitude })
  await flushPromises()
}

// Loads the time zone data, which takes longer than flushPromises waits
beforeAll(async () => {
  await timezoneAt({ latitude: 0, longitude: 0 })
})

beforeEach(() => {
  vi.clearAllMocks()
})

afterEach(() => {
  wrapper?.unmount()
})

describe('LocationPicker', () => {
  it('starts with no pin, the map looking at the center given', async () => {
    await mountPicker()

    expect(map().props('pin')).toBeNull()
    expect(map().props('center')).toEqual({ latitude: 51.6, longitude: -0.1 })
    expect(wrapper.text()).toContain('Find the location, or click the map to place the pin')
    expect(wrapper.find('#testName').classes()).toContain('is-invalid')
  })

  it('searches on Enter or Find, and fills everything from the result chosen', async () => {
    vi.mocked(searchPlaces).mockResolvedValue([GARDENS, DUBLIN])
    await mountPicker()

    await search('  gardens ')
    expect(searchPlaces).toHaveBeenCalledExactlyOnceWith('gardens')
    const results = wrapper.findAll('.list-group-item')
    expect(results.map((r) => r.text())).toEqual([
      'Piccadilly GardensPiccadilly Gardens, Manchester, United Kingdom',
      'St Stephen\'s GreenSt Stephen\'s Green, Dublin, Ireland'
    ])

    await results[1].trigger('click')
    await flushPromises()
    expect(picked()).toEqual({
      name: 'St Stephen\'s Green', address: 'St Stephen\'s Green, Dublin, Ireland', url: '',
      latitude: 53.3382, longitude: -6.2591, timezone: 'Europe/Dublin'
    })
    expect(map().props('pin')).toEqual({ latitude: 53.3382, longitude: -6.2591 })
    expect(wrapper.findAll('.list-group-item')).toHaveLength(0)
    expect(wrapper.text()).toContain('53.33820, -6.25910 · Europe/Dublin')

    await wrapper.find('#testFind').trigger('click')
    await flushPromises()
    expect(searchPlaces).toHaveBeenCalledTimes(2)
  })

  it('says when nothing is found, or the search fails', async () => {
    vi.mocked(searchPlaces).mockResolvedValue([])
    await mountPicker()
    await search('nowhere')
    expect(wrapper.text()).toContain('No places found for "nowhere"')

    vi.mocked(searchPlaces).mockRejectedValue(new ApiError(503, 'error', 'place search unavailable'))
    await search('somewhere')
    expect(wrapper.text()).toContain('Searching for places is unavailable just now')
  })

  it('suggests the name and address where the pin is placed', async () => {
    vi.mocked(findPlaceAt).mockResolvedValue(GARDENS)
    await mountPicker()

    await placePin(53.48, -2.24)
    expect(findPlaceAt).toHaveBeenCalledExactlyOnceWith(53.48, -2.24)
    expect(picked()).toEqual({
      name: 'Piccadilly Gardens', address: 'Piccadilly Gardens, Manchester, United Kingdom', url: '',
      latitude: 53.48, longitude: -2.24, timezone: 'Europe/London'
    })

    // A suggested name follows the pin; one the user typed stays
    vi.mocked(findPlaceAt).mockResolvedValue({ ...DUBLIN, latitude: 53.34, longitude: -6.26 })
    await placePin(53.34, -6.26)
    expect([picked().name, picked().timezone]).toEqual(['St Stephen\'s Green', 'Europe/Dublin'])
    await wrapper.find('#testName').setValue('Our usual corner')
    vi.mocked(findPlaceAt).mockResolvedValue(GARDENS)
    await placePin(53.4809, -2.2369)
    expect([picked().name, picked().address]).toEqual(['Our usual corner', 'Piccadilly Gardens, Manchester, United Kingdom'])
  })

  it('keeps the position when nothing is found there, or the lookup fails', async () => {
    vi.mocked(findPlaceAt).mockResolvedValue(null)
    await mountPicker()
    await placePin(0, 0)
    expect(picked()).toMatchObject({ name: '', address: '', latitude: 0, longitude: 0 })

    vi.mocked(findPlaceAt).mockRejectedValue(new ApiError(503, 'error', 'place search unavailable'))
    await placePin(51.5, -0.1)
    expect(picked()).toMatchObject({ name: '', latitude: 51.5, longitude: -0.1, timezone: 'Europe/London' })
    expect(wrapper.text()).not.toContain('Finding the address')
  })

  it('ignores the address found for a pin since moved', async () => {
    let answerFirst: (place: Place) => void = () => undefined
    vi.mocked(findPlaceAt)
      .mockReturnValueOnce(new Promise((resolve) => (answerFirst = resolve)))
      .mockResolvedValueOnce(DUBLIN)
    await mountPicker()

    await placePin(53.48, -2.24)
    expect(wrapper.text()).toContain('Finding the address')
    await placePin(53.3382, -6.2591)
    answerFirst(GARDENS)
    await flushPromises()
    expect(picked()).toMatchObject({ name: 'St Stephen\'s Green', latitude: 53.3382 })
  })

  it('edits an existing location, keeping its name when the pin moves', async () => {
    vi.mocked(findPlaceAt).mockResolvedValue(GARDENS)
    await mountPicker(pickedFrom({ ...LOCATION, url: 'https://example.org/park' }))

    expect(map().props('pin')).toEqual({ latitude: 51.6384, longitude: -0.1561 })
    expect((wrapper.find('#testUrl').element as HTMLInputElement).value).toBe('https://example.org/park')
    await placePin(51.64, -0.16)
    expect([picked().name, picked().address]).toEqual(['Oak Hill Park', GARDENS.address])
  })
})

describe('locationPicker helpers', () => {
  const complete: PickedLocation = {
    name: ' Piccadilly Gardens ', address: '  ', url: ' https://example.org ', latitude: 53.48, longitude: -2.24, timezone: 'Europe/London'
  }

  it('says what is missing', () => {
    expect(pickedLocationError(emptyPickedLocation())).toBe('Find the location, or click the map to place the pin')
    expect(pickedLocationError({ ...complete, name: '  ' })).toBe('The location needs a name')
    expect(pickedLocationError(complete)).toBeNull()
  })

  it('makes the location to send, trimmed and with blanks left out', () => {
    expect(toNewSessionLocation(complete)).toEqual({
      name: 'Piccadilly Gardens', address: null, url: 'https://example.org', latitude: 53.48, longitude: -2.24, timezone: 'Europe/London'
    })
    expect(() => toNewSessionLocation(emptyPickedLocation())).toThrow()
  })

  it('starts from a location without coordinates with no position', () => {
    expect(pickedFrom({ ...LOCATION, latitude: null, longitude: null })).toMatchObject({ name: 'Oak Hill Park', latitude: null, timezone: null })
  })

  it('finds time zones', async () => {
    expect(await timezoneAt({ latitude: 51.6582, longitude: -0.1459 })).toBe('Europe/London')
    expect(await timezoneAt({ latitude: 48.8566, longitude: 2.3522 })).toBe('Europe/Paris')
  })
})
