// A single session's page: its details for visitors and members, booking and
// the waitlist from it, a missing session, and the Share button. API calls
// are mocked; see testing/sharedMock.ts.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, type VueWrapper } from '@vue/test-utils'
import { ApiError, bookSession, getSession, joinWaitlist, type Session } from '@pfnext/shared'
import SessionView from './SessionView.vue'
import { apiError } from '@/stores/apiError'
import { setUser } from '@/stores/auth'
import { makeSession, MEMBER, NOW } from '@/testing/fixtures'
import { mountAt, waitFor } from '@/testing/mount'

vi.mock('@pfnext/shared', () => import('@/testing/sharedMock').then((m) => m.mockedShared()))

let wrapper: VueWrapper

async function mountSession(path = '/sessions/7') {
  ;({ wrapper } = await mountAt(SessionView, path, { attachTo: document.body }))
}

// Bootstrap modals open and close on a timer; the events bubble to the document
function nextModalEvent(name: 'shown.bs.modal' | 'hidden.bs.modal'): Promise<void> {
  return new Promise((resolve) => document.addEventListener(name, () => resolve(), { once: true }))
}

function button(label: string | RegExp) {
  const found = wrapper.findAll('button').find((b) => (typeof label === 'string' ? b.text() === label : label.test(b.text())))
  if (!found) {
    throw new Error(`No button "${label}" in: ${wrapper.text()}`)
  }
  return found
}

beforeEach(() => {
  vi.setSystemTime(NOW)
  vi.clearAllMocks()
  vi.mocked(getSession).mockResolvedValue(makeSession({ notes: '<p>Bring water</p>', max_booking_count: 10 }))
  setUser(MEMBER)
})

afterEach(() => {
  wrapper?.unmount()
  setUser(null)
  expect(apiError.value).toBeNull()
})

describe('SessionView', () => {
  it('shows a visitor the session with a login prompt and no booking controls', async () => {
    setUser(null)
    await mountSession()

    expect(getSession).toHaveBeenCalledExactlyOnceWith(7)
    expect(wrapper.find('h1').text()).toBe('HIIT')
    // Times are the venue's (BST in June)
    expect(wrapper.text()).toContain('Thu, 5 June 2025, 10:00–11:00')
    expect(wrapper.text()).toContain('60 minutes, tomorrow')
    expect(wrapper.text()).toContain('Oak Hill Park')
    expect(wrapper.text()).toContain('trainer')
    expect(wrapper.text()).toContain('1 member booked, 9 spaces left')
    expect(wrapper.text()).toContain('Bring water')
    expect(wrapper.text()).toContain('You are not logged in.')
    expect(wrapper.find('a.btn-success').attributes('href')).toBe('/login.html?return=/sessions/7')
    expect(wrapper.find('.card button').exists()).toBe(false)
    expect(document.title).toContain('HIIT, Thu, 5 June 2025')
  })

  it('links the location to its map on OpenStreetMap', async () => {
    await mountSession()

    const link = wrapper.find('a[title="View on OpenStreetMap"]')
    expect(link.text()).toBe('Oak Hill Park')
    expect(link.attributes('href')).toBe('https://www.openstreetmap.org/?mlat=51.63840&mlon=-0.15610#map=17/51.63840/-0.15610')
    expect(link.attributes('target')).toBe('_blank')
  })

  it('links a location without coordinates to its own page, if it has one', async () => {
    const location = { ...makeSession().location!, latitude: null, longitude: null, url: 'https://example.org/park' }
    vi.mocked(getSession).mockResolvedValue(makeSession({ location }))
    await mountSession()

    expect(wrapper.find('a[title="View on OpenStreetMap"]').exists()).toBe(false)
    const link = wrapper.findAll('a').find((a) => a.text() === 'Oak Hill Park')!
    expect([link.attributes('href'), link.attributes('target')]).toEqual(['https://example.org/park', undefined])
  })

  it('links back to the sessions on the day of the session', async () => {
    await mountSession()
    const back = wrapper.findAll('a').find((a) => a.text().includes('All Sessions'))!
    expect(back.attributes('href')).toBe('/sessions.html?day=2025-06-05')
    expect(back.text()).toBe('« All Sessions This Week')
  })

  it('names another week in the back link as that week', async () => {
    // The Monday after NOW's week
    vi.mocked(getSession).mockResolvedValue(makeSession({ datetime: '2025-06-09T09:00:00Z' }))
    await mountSession()
    const back = wrapper.findAll('a').find((a) => a.text().includes('All Sessions'))!
    expect(back.text()).toBe('« All Sessions That Week')
  })

  it('books the session in place', async () => {
    vi.mocked(bookSession).mockResolvedValue({ outcome: 'booked' })
    await mountSession()

    await button(/^Book\s·\sFree$/).trigger('click')
    await flushPromises()

    expect(bookSession).toHaveBeenCalledWith(MEMBER.id, 7, 0, 0)
    expect(button(/Booked!/).exists()).toBe(true)
    expect(wrapper.text()).toContain('2 members booked, 8 spaces left')
    expect(wrapper.find('.card').classes()).toContain('session-booked')
  })

  it('joins the waitlist of a full session and reloads it', async () => {
    const full: Session = makeSession({ max_booking_count: 1, booking_count: 1 })
    vi.mocked(getSession).mockResolvedValueOnce(full).mockResolvedValueOnce({ ...full, waitlist_rank: 2 })
    vi.mocked(joinWaitlist).mockResolvedValue({
      id: 1, rank: 2, person_id: MEMBER.id, person_name: MEMBER.name, person_email: MEMBER.email, person_status: null, session_id: 7
    })
    await mountSession()
    expect(wrapper.text()).toContain('1 member booked, full')

    const shown = nextModalEvent('shown.bs.modal')
    await button('Join Waitlist').trigger('click')
    await shown
    await flushPromises()

    expect(joinWaitlist).toHaveBeenCalledWith(MEMBER.id, 7)
    expect(getSession).toHaveBeenCalledTimes(2)
    expect(button(/On Waitlist/).text()).toContain('(2)')

    const hidden = nextModalEvent('hidden.bs.modal')
    await button('Got it!').trigger('click')
    await hidden
  })

  it('says so when there is no such session', async () => {
    vi.mocked(getSession).mockRejectedValue(new ApiError(404, 'error', 'session with id 99 not found'))
    await mountSession('/sessions/99')

    expect(wrapper.find('h1').text()).toBe('Session Not Found')
    expect(wrapper.find('a').attributes('href')).toBe('/sessions.html')
  })

  it('copies the address of the session to the clipboard', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true })
    await mountSession('/sessions/7?from=email')

    await button('Share').trigger('click')
    await flushPromises()

    expect(writeText).toHaveBeenCalledExactlyOnceWith(`${window.location.origin}/sessions/7`)
    expect(button('Link Copied').exists()).toBe(true)
    await waitFor(() => expect(button('Share').exists()).toBe(true), 3000)
  })

  it('reports a failed copy beside the button', async () => {
    Object.defineProperty(navigator, 'clipboard', { value: { writeText: vi.fn().mockRejectedValue(new Error('denied')) }, configurable: true })
    vi.spyOn(console, 'warn').mockImplementation(() => undefined)
    await mountSession()

    await button('Share').trigger('click')
    await flushPromises()

    expect(wrapper.text()).toContain('Could not copy the link')
  })
})
