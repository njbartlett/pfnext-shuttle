// A session's weather indicator, from the server's fake forecasts
// (WEATHER_FAKE=true in env.ts), so MET Norway is never contacted
import type { APIRequestContext } from '@playwright/test'
import { createSession, deleteSession, loginApi } from './api'
import { ADMIN, daysAhead, expect, MEMBER, test, weekOf } from './fixtures'

test.use({ storageState: MEMBER.state })

let admin: APIRequestContext
let sessionId: number
const notes = `e2e weather ${Date.now()}`
const datetime = daysAhead(2)

test.beforeAll(async ({ playwright, baseURL }) => {
  admin = await loginApi(playwright, baseURL, ADMIN)
  sessionId = await createSession(admin, { datetime, notes })
})

test.afterAll(async () => {
  if (sessionId) {
    await deleteSession(admin, sessionId)
  }
  await admin.dispose()
})

test('an upcoming session shows its weather and temperature', async ({ page }) => {
  await page.goto(`/sessions.html?week=${weekOf(datetime)}`)

  const card = page.locator('.hover-expand', { hasText: notes })
  const indicator = card.locator('.weather-indicator')
  await expect(indicator).toBeVisible()
  await expect(indicator.locator('i.bi')).toHaveClass(/bi-(sun|moon|cloud)/)
  await expect(indicator).toHaveText(/-?\d+°C$/)
  await expect(indicator).toHaveAttribute('title', /Forecast for the hour from \d\d:00\./)
  await expect(page.getByText('Weather forecasts from MET Norway')).toBeVisible()
})
