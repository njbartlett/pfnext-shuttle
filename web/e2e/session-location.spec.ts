// The admin puts a session somewhere not in the location list, found by
// search and placed on the map, and the session's page links to it on
// OpenStreetMap. Places are the server's fake ones (PLACES_FAKE=true in
// env.ts), and the map's tiles are never fetched (fixtures.ts), so neither
// Nominatim nor OpenStreetMap's tile servers are contacted.
import type { APIRequestContext } from '@playwright/test'
import { deleteSession, loginApi } from './api'
import { ADMIN, daysAhead, expect, isoDate, SESSION_TYPE_NAME, test, TRAINER } from './fixtures'

test.use({ storageState: ADMIN.state })

let admin: APIRequestContext
let sessionId: number | null = null
const date = daysAhead(6)

test.beforeAll(async ({ playwright, baseURL }) => {
  admin = await loginApi(playwright, baseURL, ADMIN)
})

test.afterAll(async () => {
  if (sessionId) {
    await deleteSession(admin, sessionId)
  }
  await admin.dispose()
})

test('the admin holds a session somewhere chosen on the map', async ({ page }) => {
  await page.goto('/edit_session.html')
  await page.getByLabel('Date').fill(isoDate(date))
  await page.getByLabel('Time').fill('09:00')
  await page.getByLabel('Duration').fill('60')
  await page.getByLabel('Type').selectOption({ label: SESSION_TYPE_NAME })
  await page.getByLabel('Trainer').selectOption({ label: TRAINER.name })
  await page.getByLabel('Location', { exact: true }).selectOption({ label: 'Somewhere else…' })
  const save = page.getByRole('button', { name: 'Save', exact: true })
  await expect(page.locator('.location-map.leaflet-container')).toBeVisible()
  await expect(save).toBeDisabled()

  // Find it; Enter searches rather than saving the form
  await page.getByLabel('Search for a place').fill('Victoria Park')
  await page.getByLabel('Search for a place').press('Enter')
  await page.getByRole('button', { name: /victoria park North/ }).click()
  const name = page.getByLabel('Name', { exact: true })
  await expect(name).toHaveValue('victoria park North')
  await expect(page.getByText('53.47940, -2.24530 · Europe/London')).toBeVisible()
  await name.fill('Victoria Park')

  // Move the pin: the address follows, the name typed is kept
  await page.locator('.location-map').click()
  await expect(page.getByLabel('Address')).toHaveValue('Fake Field, Fakeham, London, United Kingdom')
  await expect(name).toHaveValue('Victoria Park')
  await expect(save).toBeEnabled()
  await save.click()
  await expect(page).toHaveURL(/\/edit_session\.html\?edit=\d+$/)
  sessionId = Number(new URL(page.url()).searchParams.get('edit'))

  // Reopened, it is still somewhere else
  await page.reload()
  await expect(page.getByLabel('Location', { exact: true })).toHaveValue('other')
  await expect(name).toHaveValue('Victoria Park')

  // Its page links the name to the map
  await page.goto(`/sessions/${sessionId}`)
  const link = page.getByRole('link', { name: 'Victoria Park' })
  await expect(link).toHaveAttribute('href', /^https:\/\/www\.openstreetmap\.org\/\?mlat=53\.\d+&mlon=-2\.\d+#map=17\//)
  await expect(page.getByText('Fake Field, Fakeham, London, United Kingdom')).toBeVisible()
})
