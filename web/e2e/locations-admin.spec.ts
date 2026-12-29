// The admin adds a location on the locations page, finds it offered in the
// session editor, renames it and deletes it. Places are the server's fake
// ones (PLACES_FAKE=true in env.ts), and map tiles are never fetched
// (fixtures.ts).
import { ADMIN, expect, test } from './fixtures'

test.use({ storageState: ADMIN.state })

const name = `E2E Park ${Date.now()}`

test('the admin adds, renames and deletes a location', async ({ page }) => {
  await page.goto('/locations_admin.html')
  await expect(page.getByRole('heading', { name: 'Manage Locations' })).toBeVisible()
  await expect(page.locator('tr', { hasText: 'Oak Hill Park' })).toBeVisible()
  const create = page.getByRole('button', { name: 'Create' })
  await expect(create).toBeDisabled()

  // Find it, and name it
  await page.getByLabel('Search for a place').fill('Victoria Park')
  await page.getByRole('button', { name: 'Find' }).click()
  await page.getByRole('button', { name: /victoria park North/ }).click()
  await page.getByLabel('Name', { exact: true }).fill(name)
  await create.click()
  await expect(page.getByText(`Created ${name}`)).toBeVisible()
  const row = page.locator('tr', { hasText: name })
  await expect(row).toContainText('0 / 0')

  // The session editor offers it
  await page.goto('/edit_session.html')
  await expect(page.getByLabel('Location', { exact: true }).locator('option', { hasText: name })).toHaveCount(1)

  // Renamed
  await page.goto('/locations_admin.html')
  await row.getByRole('button', { name: `Edit ${name}` }).click()
  await expect(page.getByLabel('Name', { exact: true })).toHaveValue(name)
  await page.getByLabel('Name', { exact: true }).fill(`${name} East`)
  await page.getByRole('button', { name: 'Save' }).click()
  await expect(page.getByText('Saved!')).toBeVisible()
  const renamed = page.locator('tr', { hasText: `${name} East` })
  await expect(renamed).toBeVisible()

  // Deleted
  await renamed.getByRole('button', { name: `Delete ${name} East` }).click()
  const dialog = page.locator('.modal.show')
  await expect(dialog).toContainText('No sessions are held there.')
  await dialog.getByRole('button', { name: 'Delete' }).click()
  await expect(renamed).toHaveCount(0)
})
