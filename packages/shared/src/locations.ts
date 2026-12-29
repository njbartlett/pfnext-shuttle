// The location table (backend src/locations.rs): the places sessions are
// usually held. Anyone can list them; only admins can change them.
import { apiRequest } from './api'
import type { LocationDetails, LocationPreset, LocationUpdate, LocationUsage } from './types'

// All the locations, by name
export async function listLocations(): Promise<LocationPreset[]> {
  return apiRequest<LocationPreset[]>('/locations')
}

// How many sessions each location has
export async function listLocationUsage(): Promise<LocationUsage[]> {
  return apiRequest<LocationUsage[]>('/locations/usage')
}

// Rejects with an ApiError: 409 if another location has the name
export async function createLocation(details: LocationDetails): Promise<LocationPreset> {
  return apiRequest<LocationPreset>('/locations', { method: 'POST', body: details })
}

// With updateSessions, the upcoming sessions held there get the new details
// too; past sessions keep theirs. Rejects with an ApiError: 409 if another
// location has the name
export async function updateLocation(locationId: number, details: LocationDetails, updateSessions: boolean): Promise<LocationUpdate> {
  return apiRequest<LocationUpdate>(`/locations/${locationId}`, {
    method: 'PUT', body: details, query: { update_sessions: updateSessions }
  })
}

// Sessions held there keep their copy of its details
export async function deleteLocation(locationId: number): Promise<void> {
  await apiRequest<unknown>(`/locations/${locationId}`, { method: 'DELETE' })
}
