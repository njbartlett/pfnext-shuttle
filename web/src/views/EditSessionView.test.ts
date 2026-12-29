// The session editor: filling the form from ?edit= and ?copy=, saving,
// validation and the return link. API calls are mocked.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h } from 'vue'
import { flushPromises, type VueWrapper } from '@vue/test-utils'
import type { Router } from 'vue-router'
import {
  createSession, findPlaceAt, getSession, listLocations, listSessionTypes, listUsers, updateSession, type NewSession
} from '@pfnext/shared'
import EditSessionView from './EditSessionView.vue'
import { timezoneAt } from '@/components/locationPicker'
import { apiError } from '@/stores/apiError'
import { setUser } from '@/stores/auth'
import { ADMIN, LOCATION, makeSession, makeUserRecord, SESSION_TYPE, TRAINER } from '@/testing/fixtures'
import { mountAt, waitFor } from '@/testing/mount'

vi.mock('@pfnext/shared', () => import('@/testing/sharedMock').then((m) => m.mockedShared()))

// The location picker's map (Leaflet does not run in jsdom), marked as a
// module so that defineAsyncComponent takes its default export
const MapStub = defineComponent({
  name: 'LocationMap',
  props: { pin: { type: Object, default: null }, center: { type: Object, required: true } },
  emits: ['pick'],
  setup: () => () => h('div')
})
vi.mock('@/components/LocationMap.vue', () => ({ __esModule: true, default: MapStub }))

const NO_TRAINER_TYPE = { id: 2, name: 'On The Move', requires_trainer: false, cost: 0, deprecated: false }

// Session 7 as the API returns it: 45 minutes, 4 to 10 bookings, 1h30 deadline
const STORED = makeSession({
  datetime: '2025-06-05T09:30:00Z',
  duration_mins: 45,
  max_booking_count: 10,
  min_booking_count: 4,
  cost: 2,
  booking_deadline_duration_mins: 90
})

// The same session as the editor sends it back
const REQUEST: NewSession = {
  datetime: '2025-06-05T09:30:00.000Z',
  duration_mins: 45,
  session_type_id: SESSION_TYPE.id,
  location_id: LOCATION.id,
  trainer_id: TRAINER.id,
  cost: 2,
  max_bookings: 10,
  min_bookings: 4,
  notes: 'Bring water',
  booking_deadline_mins: 90
}

let wrapper: VueWrapper
let router: Router

async function mountEditor(path: string) {
  ;({ wrapper, router } = await mountAt(EditSessionView, path))
}

function value(selector: string): string {
  return (wrapper.find(selector).element as HTMLInputElement | HTMLSelectElement).value
}

function heading(): string {
  return wrapper.find('h2').text()
}

function formValues() {
  return {
    date: value('#editSessionDate'),
    time: value('#editSessionTime'),
    duration: value('#editSessionDuration'),
    type: value('#editSessionType'),
    cost: value('#editSessionCost'),
    limitEnabled: (wrapper.find('input[type=checkbox]').element as HTMLInputElement).checked,
    limit: value('#editSessionBookingLimit'),
    minBookings: value('#editSessionMinBookings'),
    trainer: value('#editSessionTrainer'),
    location: value('#editSessionLocation'),
    deadlineHours: value('#editSessionBookingDeadlineHours'),
    deadlineMins: value('#editSessionBookingDeadlineMins'),
    notes: value('#editSessionNotes')
  }
}

const STORED_FORM = {
  date: '2025-06-05',
  time: '09:30',
  duration: '45',
  type: '1',
  cost: '2',
  limitEnabled: true,
  limit: '10',
  minBookings: '4',
  trainer: '2',
  location: '3',
  deadlineHours: '1',
  deadlineMins: '30',
  notes: 'Bring water'
}

beforeEach(() => {
  vi.clearAllMocks()
  vi.mocked(listSessionTypes).mockResolvedValue([SESSION_TYPE, NO_TRAINER_TYPE])
  vi.mocked(listUsers).mockResolvedValue([makeUserRecord(TRAINER)])
  vi.mocked(listLocations).mockResolvedValue([LOCATION])
  vi.mocked(getSession).mockResolvedValue(STORED)
  setUser(ADMIN)
})

afterEach(() => {
  wrapper?.unmount()
  setUser(null)
  expect(apiError.value).toBeNull()
})

describe('EditSessionView opening', () => {
  it('starts empty with saving disabled', async () => {
    await mountEditor('/edit_session.html')

    expect(heading()).toBe('Create New Session')
    expect(getSession).not.toHaveBeenCalled()
    expect(listSessionTypes).toHaveBeenCalledWith(false)
    expect(listUsers).toHaveBeenCalledWith({ role: 'trainer' })
    expect(wrapper.find('#editSessionSubmit').attributes('disabled')).toBeDefined()
    expect(wrapper.find('#editSessionType').findAll('option').map((o) => o.text())).toEqual(['Type…', 'HIIT', 'On The Move'])
    expect(value('#editSessionMinBookings')).toBe('0')
  })

  it('fills the form from ?edit=', async () => {
    await mountEditor('/edit_session.html?edit=7')

    expect(getSession).toHaveBeenCalledWith(7)
    expect(heading()).toBe('Edit Session')
    expect(formValues()).toEqual(STORED_FORM)
    expect(wrapper.text()).toContain('Deadline to book is 05/06/2025, 08:00')
    expect(wrapper.find('#editSessionSubmit').attributes('disabled')).toBeUndefined()
  })

  it('fills the form from ?copy= as a new session', async () => {
    await mountEditor('/edit_session.html?copy=7')

    expect(getSession).toHaveBeenCalledWith(7)
    expect(heading()).toBe('Create New Session')
    expect(formValues()).toEqual(STORED_FORM)
  })
})

describe('EditSessionView saving', () => {
  it('updates the edited session and confirms', async () => {
    vi.mocked(updateSession).mockResolvedValue(undefined)
    await mountEditor('/edit_session.html?edit=7')

    await wrapper.find('#editSessionNotes').setValue('Bring water and a mat')
    await wrapper.find('#editSessionSubmit').trigger('click')
    await flushPromises()

    expect(updateSession).toHaveBeenCalledWith(7, { ...REQUEST, notes: 'Bring water and a mat' })
    expect(createSession).not.toHaveBeenCalled()
    expect(wrapper.text()).toContain('Saved!')
    expect(router.currentRoute.value.query).toEqual({ edit: '7' })
  })

  it('creates a copy and switches to editing the new session', async () => {
    vi.mocked(createSession).mockResolvedValue(42)
    await mountEditor('/edit_session.html?copy=7')

    await wrapper.find('#editSessionSubmit').trigger('click')
    await flushPromises()

    expect(createSession).toHaveBeenCalledWith(REQUEST)
    expect(updateSession).not.toHaveBeenCalled()
    expect(getSession).toHaveBeenLastCalledWith(42)
    expect(router.currentRoute.value.query).toEqual({ edit: '42' })
    expect(heading()).toBe('Edit Session')
  })

  it('saves and keeps the form as the template for another', async () => {
    vi.mocked(updateSession).mockResolvedValue(undefined)
    await mountEditor('/edit_session.html?edit=7')

    await wrapper.find('#editSessionSubmitAndCreate').trigger('click')
    await flushPromises()

    expect(updateSession).toHaveBeenCalledWith(7, REQUEST)
    expect(router.currentRoute.value.query).toEqual({ copy: '7' })
    expect(heading()).toBe('Create New Session')
    expect(formValues()).toEqual(STORED_FORM)
  })
})

describe('EditSessionView somewhere else', () => {
  // Loads the time zone data, which takes longer than flushPromises waits
  beforeAll(async () => {
    await timezoneAt({ latitude: 0, longitude: 0 })
  })

  const GARDENS = {
    name: 'Piccadilly Gardens', address: 'Piccadilly Gardens, Manchester, United Kingdom', url: null,
    latitude: 53.4809, longitude: -2.2369, timezone: 'Europe/London'
  }

  function map() {
    return wrapper.findComponent(MapStub)
  }

  it('offers the listed locations, somewhere else, or none', async () => {
    await mountEditor('/edit_session.html')

    expect(wrapper.find('#editSessionLocation').findAll('option').map((o) => o.text())).toEqual(['Oak Hill Park', 'Somewhere else…', 'None'])
    expect(value('#editSessionLocation')).toBe('none')
    expect(map().exists()).toBe(false)
  })

  it('saves a session somewhere chosen on the map', async () => {
    vi.mocked(findPlaceAt).mockResolvedValue({ name: GARDENS.name, address: GARDENS.address, latitude: 53.48, longitude: -2.24 })
    vi.mocked(updateSession).mockResolvedValue(undefined)
    await mountEditor('/edit_session.html?edit=7')

    await wrapper.find('#editSessionLocation').setValue('other')
    await flushPromises()
    // The map looks at the location last chosen until the pin is placed
    expect(map().props()).toEqual({ pin: null, center: { latitude: LOCATION.latitude, longitude: LOCATION.longitude } })
    expect(wrapper.find('#editSessionSubmit').attributes('disabled')).toBeDefined()

    map().vm.$emit('pick', { latitude: GARDENS.latitude, longitude: GARDENS.longitude })
    await flushPromises()
    expect(value('#editSessionCustomLocationName')).toBe('Piccadilly Gardens')
    expect(wrapper.find('#editSessionSubmit').attributes('disabled')).toBeUndefined()

    // A name is required
    await wrapper.find('#editSessionCustomLocationName').setValue(' ')
    expect(wrapper.find('#editSessionSubmit').attributes('disabled')).toBeDefined()
    await wrapper.find('#editSessionCustomLocationName').setValue('Piccadilly Gardens')

    await wrapper.find('#editSessionSubmit').trigger('click')
    await flushPromises()
    expect(updateSession).toHaveBeenCalledWith(7, { ...REQUEST, location_id: null, location: GARDENS })
  })

  it('opens a session held somewhere else with its location in the picker', async () => {
    vi.mocked(getSession).mockResolvedValue({ ...STORED, location: { id: null, ...GARDENS, url: 'https://example.org/gardens' } })
    vi.mocked(createSession).mockResolvedValue(42)
    await mountEditor('/edit_session.html?copy=7')

    expect(value('#editSessionLocation')).toBe('other')
    expect(map().props('pin')).toEqual({ latitude: GARDENS.latitude, longitude: GARDENS.longitude })
    expect(value('#editSessionCustomLocationAddress')).toBe(GARDENS.address)

    await wrapper.find('#editSessionSubmit').trigger('click')
    await flushPromises()
    expect(createSession).toHaveBeenCalledWith({ ...REQUEST, location_id: null, location: { ...GARDENS, url: 'https://example.org/gardens' } })
  })

  it('saves a session with no location', async () => {
    vi.mocked(updateSession).mockResolvedValue(undefined)
    await mountEditor('/edit_session.html?edit=7')

    await wrapper.find('#editSessionLocation').setValue('none')
    await wrapper.find('#editSessionSubmit').trigger('click')
    await flushPromises()
    expect(updateSession).toHaveBeenCalledWith(7, { ...REQUEST, location_id: null })
    expect(vi.mocked(updateSession).mock.calls[0][1]).not.toHaveProperty('location')
  })
})

describe('EditSessionView validation', () => {
  it('requires a trainer for session types that need one', async () => {
    await mountEditor('/edit_session.html?copy=7')

    // setValue() on an <option> selects it (the "None" option has a null value)
    const trainerOptions = wrapper.find('#editSessionTrainer').findAll('option')
    await trainerOptions[trainerOptions.length - 1].setValue()
    expect(wrapper.text()).toContain("Sessions of type 'HIIT' require a trainer to be selected.")
    expect(wrapper.find('#editSessionSubmit').attributes('disabled')).toBeDefined()

    // A type without that requirement clears the error and brings its own cost
    await wrapper.find('#editSessionType').setValue(String(NO_TRAINER_TYPE.id))
    expect(wrapper.text()).not.toContain('require a trainer')
    expect(value('#editSessionCost')).toBe('0')
    expect(wrapper.find('#editSessionSubmit').attributes('disabled')).toBeUndefined()
  })
})

describe('EditSessionView minimum bookings', () => {
  it('sends a changed minimum', async () => {
    vi.mocked(updateSession).mockResolvedValue(undefined)
    await mountEditor('/edit_session.html?edit=7')

    await wrapper.find('#editSessionMinBookings').setValue('0')
    await wrapper.find('#editSessionSubmit').trigger('click')
    await flushPromises()

    expect(updateSession).toHaveBeenCalledWith(7, { ...REQUEST, min_bookings: 0 })
  })

  it('rejects a negative minimum or one above the maximum', async () => {
    await mountEditor('/edit_session.html?edit=7')

    await wrapper.find('#editSessionMinBookings').setValue('-1')
    expect(wrapper.text()).toContain('Min bookings must be a non-negative whole number')
    expect(wrapper.find('#editSessionSubmit').attributes('disabled')).toBeDefined()

    await wrapper.find('#editSessionMinBookings').setValue('11')
    expect(wrapper.text()).toContain('Min bookings cannot be more than max bookings')
    expect(wrapper.find('#editSessionSubmit').attributes('disabled')).toBeDefined()

    // Without a maximum, any minimum is allowed
    await wrapper.find('input[type=checkbox]').setValue(false)
    expect(wrapper.text()).not.toContain('Min bookings cannot be more than max bookings')
    expect(wrapper.find('#editSessionSubmit').attributes('disabled')).toBeUndefined()
  })

  it('defaults a new session to 3 if paid and 0 if free, until the user sets it', async () => {
    await mountEditor('/edit_session.html')

    // HIIT costs 1; On The Move is free
    await wrapper.find('#editSessionType').setValue(String(SESSION_TYPE.id))
    expect(value('#editSessionMinBookings')).toBe('3')
    await wrapper.find('#editSessionType').setValue(String(NO_TRAINER_TYPE.id))
    expect(value('#editSessionMinBookings')).toBe('0')
    await wrapper.find('#editSessionCost').setValue('2')
    expect(value('#editSessionMinBookings')).toBe('3')

    await wrapper.find('#editSessionMinBookings').setValue('5')
    await wrapper.find('#editSessionCost').setValue('0')
    expect(value('#editSessionMinBookings')).toBe('5')
  })

  it('keeps an existing session\'s minimum when its cost changes', async () => {
    await mountEditor('/edit_session.html?edit=7')

    await wrapper.find('#editSessionCost').setValue('0')
    expect(value('#editSessionMinBookings')).toBe('4')
  })
})

describe('EditSessionView closing', () => {
  it('returns to the ?return= page', async () => {
    await mountEditor('/edit_session.html?edit=7&return=/sessions.html?week=2025-06-02')

    await wrapper.find('.btn-close').trigger('click')
    // The sessions page is lazy-loaded, so the navigation takes longer than a tick
    await waitFor(() => expect(router.currentRoute.value.fullPath).toBe('/sessions.html?week=2025-06-02'))
  })

  it('falls back to the sessions page', async () => {
    await mountEditor('/edit_session.html?edit=7')

    await wrapper.find('.btn-close').trigger('click')
    await waitFor(() => expect(router.currentRoute.value.fullPath).toBe('/sessions.html'))
  })
})
